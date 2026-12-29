//! Windows app mode ([`super::apps`]): one app's window through UI
//! Automation, without the window coming forward or the user's pointer
//! moving.
//!
//! - The tree is the app's frontmost window (a dialog it has open, else its
//!   main window) in UI Automation's control view, read in one cached call.
//!   A classic menu bar is listed from the window's menu instead: its
//!   top-level items, plus the one menu the agent opened, without opening it
//!   on screen.
//! - The image is `PrintWindow` of that window, which draws it while other
//!   windows cover it; the compositor's copy where that comes out black
//!   ([`super::windows_capture`]). A minimized window is restored behind the
//!   others first.
//! - Clicks invoke, toggle, select or expand the element through its control
//!   patterns, or do its default action; a point resolves to the element under
//!   it in the latest state. Double-clicks do the default action. Clicking a
//!   text field makes it the field `type_text` writes to.
//! - What no pattern covers (canvases, drags, context menus, clicks with keys
//!   held) goes to the window as pointer input of its own
//!   ([`super::windows_input`]).
//! - Typing is `WM_CHAR` messages posted to the field's window, or to the
//!   browser window that draws it. XAML and WPF fields take their text
//!   through the value pattern. Plain keys are posted key messages; a
//!   shortcut is the classic menu item that shows it, else a key press with
//!   Ctrl, Alt or Shift down for that app alone.
//! - Scrolling uses the scroll pattern of the element or its nearest
//!   scrollable ancestor, else the wheel.
//! - Open context menus and dropdowns are listed after the window's own
//!   elements ([`super::windows_popups`]).
//!
//! What still has no route (XAML content without an action, system
//! drag-and-drop) fails with [`Foreground`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail, ensure};
use windows::Win32::Foundation::{HWND as UiaHwnd, RECT};
use windows::Win32::System::Com::{
    COINIT, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::*;
use windows::core::Interface;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HWND, LPARAM, POINT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, GetDC, SelectObject,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::Threading::GetProcessId;
use windows_sys::Win32::UI::HiDpi::{GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    IsWindowEnabled, MAPVK_VK_TO_VSC, MapVirtualKeyW,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_SETCHECK, BN_CLICKED, EnumWindows, GA_PARENT, GA_ROOT, GUITHREADINFO, GW_OWNER, GWL_EXSTYLE,
    GWL_STYLE, GetAncestor, GetClassNameW, GetDlgCtrlID, GetForegroundWindow, GetGUIThreadInfo,
    GetMenu, GetMenuItemCount, GetMenuItemInfoW, GetMenuItemRect, GetNextDlgGroupItem, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HMENU, HWND_BOTTOM,
    IsIconic, IsWindowVisible, MENUITEMINFOW, MFS_CHECKED, MFS_DISABLED, MFT_SEPARATOR, MIIM_FTYPE,
    MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU, PW_RENDERFULLCONTENT, PostMessageW,
    SMTO_ABORTIFHUNG, SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SendMessageTimeoutW, SetWindowPos, ShowWindowAsync, WM_CHAR, WM_CLOSE, WM_COMMAND,
    WM_KEYDOWN, WM_KEYUP, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

use super::Rgba;
use super::action::{Chord, Key, Modifier, MouseButton, NamedKey, ScrollDirection};
use super::apps::{
    AppDesktop, AppRef, AppSummary, Foreground, Handle, MAX_NODES, Node, Performed, Place, Pointer,
    SecureField, Snapshot, Step,
};
use super::protected::TargetApp;
use super::windows::{
    DpiScope, Gdi, app_for_pid, automation, executable, file_description, halterio_executable,
    virtual_key, wide, window_pid,
};
use super::windows_front::{Front, has_lost_focus};
use super::windows_input::{self, Delivery};
use super::windows_lift::Lifted;
use super::{windows_capture, windows_popups};

/// The whole tree walk stops here and lists what it has.
const WALK_BUDGET: Duration = Duration::from_secs(4);
const MAX_DEPTH: usize = 60;
/// Menus nest this deep at most in a listing.
const MAX_MENU_DEPTH: usize = 4;
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a page keeps drawing after a step.
const REACTS: Duration = Duration::from_millis(150);
/// How long an open menu waits for the agent's next step.
const MENU_WAITS: Duration = Duration::from_secs(15);
/// How long after its first window an app may still come to the front.
const LAUNCH_SETTLES: Duration = Duration::from_millis(2_400);
/// How long a first window on the hidden desktop gets to fill in.
pub(super) const FILLS_IN: Duration = Duration::from_millis(800);
/// How long a browser may take to describe its page the first time.
const PAGE_WAIT: Duration = Duration::from_millis(4_000);
/// Keys that can move an app's own caret to another field.
const LEAVES_FIELD: [NamedKey; 3] = [NamedKey::Tab, NamedKey::Enter, NamedKey::Escape];
/// How long a posted key press gets to be translated before the next input.
const KEY_SETTLE: Duration = Duration::from_millis(40);
/// Smaller windows are tooltips, grips and helpers, not something to use.
const MIN_WINDOW_SIDE: i32 = 40;
/// `UIA_E_TIMEOUT`: the app did not answer in time.
const UIA_TIMEOUT: u32 = 0x8013_1505;
/// Top-level windows that are the shell's, not an app's.
const SHELL_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "#32768",
    "tooltips_class32",
];

/// Roles by control type, `UIA_ButtonControlTypeId` (50000) onwards.
const ROLES: [&str; 41] = [
    "button",
    "calendar",
    "checkBox",
    "comboBox",
    "edit",
    "link",
    "image",
    "listItem",
    "list",
    "menu",
    "menuBar",
    "menuItem",
    "progressBar",
    "radioButton",
    "scrollBar",
    "slider",
    "spinner",
    "statusBar",
    "tab",
    "tabItem",
    "text",
    "toolBar",
    "toolTip",
    "tree",
    "treeItem",
    "custom",
    "group",
    "thumb",
    "dataGrid",
    "dataItem",
    "document",
    "splitButton",
    "window",
    "pane",
    "header",
    "headerItem",
    "table",
    "titleBar",
    "separator",
    "semanticZoom",
    "appBar",
];

/// Roles listed even without a label.
const LISTED_ROLES: &[&str] = &[
    "button",
    "calendar",
    "checkBox",
    "comboBox",
    "edit",
    "link",
    "listItem",
    "list",
    "menuBar",
    "menuItem",
    "radioButton",
    "slider",
    "spinner",
    "tab",
    "tabItem",
    "tree",
    "treeItem",
    "dataGrid",
    "dataItem",
    "document",
    "splitButton",
    "window",
    "headerItem",
    "table",
];

/// Roles that are only structure unless they carry a label or value.
const QUIET_ROLES: &[&str] = &[
    "",
    "text",
    "image",
    "group",
    "pane",
    "custom",
    "separator",
    "toolBar",
    "statusBar",
    "titleBar",
    "header",
    "appBar",
];

/// Roles whose subtree is noise to an agent.
const SKIPPED_ROLES: &[&str] = &["scrollBar", "thumb", "toolTip"];

/// Roles whose value is noise (a window's or pane's scroll state, the
/// title bar's copy of the title).
const VALUELESS_ROLES: &[&str] = &["window", "pane", "scrollBar", "titleBar"];

/// Roles a click makes the target of `type_text`.
const TEXT_ROLES: &[&str] = &["edit", "document"];

/// Roles that are a surface rather than a control: where on it a click lands
/// matters, so an ancestor's action is no substitute.
const SURFACE_ROLES: &[&str] = &["", "custom", "document", "pane", "window"];

const PROPERTIES: &[UIA_PROPERTY_ID] = &[
    UIA_NamePropertyId,
    UIA_ControlTypePropertyId,
    UIA_IsEnabledPropertyId,
    UIA_HasKeyboardFocusPropertyId,
    UIA_IsPasswordPropertyId,
    UIA_BoundingRectanglePropertyId,
    UIA_ValueValuePropertyId,
    UIA_ValueIsReadOnlyPropertyId,
    UIA_RangeValueValuePropertyId,
    UIA_ToggleToggleStatePropertyId,
    UIA_SelectionItemIsSelectedPropertyId,
    UIA_ExpandCollapseExpandCollapseStatePropertyId,
    UIA_AutomationIdPropertyId,
];

const PATTERNS: &[UIA_PATTERN_ID] = &[
    UIA_InvokePatternId,
    UIA_ValuePatternId,
    UIA_RangeValuePatternId,
    UIA_TogglePatternId,
    UIA_SelectionItemPatternId,
    UIA_ExpandCollapsePatternId,
];

/// A UI Automation element.
#[derive(Clone)]
struct Element(IUIAutomationElement);

// SAFETY: as `super::windows::Automation`: elements live in the process's
// multithreaded apartment, where they are free-threaded.
unsafe impl Send for Element {}
unsafe impl Sync for Element {}

fn role(kind: UIA_CONTROLTYPE_ID) -> &'static str {
    usize::try_from(kind.0 - UIA_ButtonControlTypeId.0)
        .ok()
        .and_then(|i| ROLES.get(i))
        .copied()
        .unwrap_or("")
}

fn text(value: windows::core::Result<windows::core::BSTR>) -> String {
    value
        .map(|s| s.to_string().trim().to_string())
        .unwrap_or_default()
}

/// A label on one line: the tree lists one element per line.
fn one_line(label: &str) -> String {
    label.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn timed_out(error: &windows::core::Error) -> bool {
    error.code().0 as u32 == UIA_TIMEOUT
}

impl Element {
    fn role(&self) -> &'static str {
        // SAFETY: a property read on a live element.
        role(unsafe { self.0.CurrentControlType() }.unwrap_or_default())
    }

    fn name(&self) -> String {
        // SAFETY: as above.
        text(unsafe { self.0.CurrentName() })
    }

    fn describe(&self) -> String {
        let name = self.name();
        let role = match self.role() {
            "" => "element",
            role => role,
        };
        if name.is_empty() {
            role.to_string()
        } else {
            format!("{role} \"{name}\"")
        }
    }

    fn password(&self) -> bool {
        // SAFETY: as above.
        unsafe { self.0.CurrentIsPassword() }.is_ok_and(|b| b.as_bool())
    }

    /// The control pattern `id`, when the element supports it.
    fn pattern<T: Interface>(&self, id: UIA_PATTERN_ID) -> Option<T> {
        // SAFETY: a pattern query on a live element.
        unsafe { self.0.GetCurrentPatternAs::<T>(id) }.ok()
    }

    fn parent(&self) -> Option<Element> {
        let automation = automation().ok()?;
        // SAFETY: tree navigation on a live client and element.
        unsafe {
            automation
                .ControlViewWalker()
                .ok()?
                .GetParentElement(&self.0)
                .ok()
        }
        .map(Element)
    }

    /// The element itself, then up to `levels` ancestors.
    fn lineage(&self, levels: usize) -> impl Iterator<Item = Element> {
        std::iter::successors(Some(self.clone()), Element::parent).take(levels + 1)
    }

    /// The window the element is drawn in, when it has one of its own.
    fn window(&self) -> Option<HWND> {
        // SAFETY: a property read on a live element.
        let hwnd = unsafe { self.0.CurrentNativeWindowHandle() }.ok()?;
        (!hwnd.0.is_null()).then_some(hwnd.0 as HWND)
    }

    fn default_action(&self) -> Option<String> {
        let legacy: IUIAutomationLegacyIAccessiblePattern =
            self.pattern(UIA_LegacyIAccessiblePatternId)?;
        // SAFETY: a property read on a live pattern.
        let action = text(unsafe { legacy.CurrentDefaultAction() });
        (!action.is_empty()).then_some(action)
    }

    /// A window-based control (classic Win32, Windows Forms). UI Automation
    /// serves these through client-side proxies whose invoke, toggle and
    /// value routes bring the window to the front; the control's own
    /// accessibility object acts inside the app and leaves it where it is.
    fn proxied(&self) -> bool {
        // SAFETY: a property read on a live element.
        let framework = text(unsafe { self.0.CurrentFrameworkId() });
        matches!(framework.as_str(), "Win32" | "WinForm")
    }
}

/// `SELFLAG_TAKESELECTION`: select the item alone, without taking focus.
const SELFLAG_TAKESELECTION: i32 = 2;

/// Click a window-based control through its own accessibility object: select
/// a list, tree or tab item, else do its default action. `None` when the
/// element is not window-based or offers neither.
fn legacy_click(target: &Element) -> Option<anyhow::Result<String>> {
    if !target.proxied() {
        return None;
    }
    let selectable = matches!(
        target.role(),
        "listItem" | "treeItem" | "tabItem" | "dataItem" | "radioButton"
    );
    target.lineage(3).find_map(|element| {
        let legacy: IUIAutomationLegacyIAccessiblePattern =
            element.pattern(UIA_LegacyIAccessiblePatternId)?;
        if selectable && element.0 == target.0 {
            // SAFETY: a pattern call on a live element.
            return Some(
                unsafe { legacy.Select(SELFLAG_TAKESELECTION) }
                    .map(|()| format!("Selected {}", element.describe()))
                    .map_err(Into::into),
            );
        }
        let action = element.default_action()?;
        // SAFETY: as above.
        Some(match unsafe { legacy.DoDefaultAction() } {
            Ok(()) => Ok(format!("Did \"{action}\" on {}", element.describe())),
            Err(error) if timed_out(&error) => Ok(format!(
                "Did \"{action}\" on {}; the app is still busy, so a dialog may have opened",
                element.describe()
            )),
            Err(error) => Err(error.into()),
        })
    })
}

/// A cached pattern from the walk, when the element has it.
fn cached<T: Interface>(element: &IUIAutomationElement, id: UIA_PATTERN_ID) -> Option<T> {
    // SAFETY: the pattern was requested in the walk's cache request.
    unsafe { element.GetCachedPatternAs::<T>(id) }.ok()
}

/// A default action's short name: `Double Click` → `doubleClick`.
fn action_name(raw: &str) -> String {
    let mut words = raw.split_whitespace();
    let Some(first) = words.next() else {
        return String::new();
    };
    let mut name = first.to_lowercase();
    for word in words {
        let mut chars = word.chars();
        if let Some(c) = chars.next() {
            name.extend(c.to_uppercase());
            name.push_str(&chars.as_str().to_lowercase());
        }
    }
    name
}

/// An item of a window's classic menu.
#[derive(Debug, Clone)]
struct MenuRef {
    /// The window whose menu it is.
    window: usize,
    /// Its command id; `None` for a submenu.
    command: Option<u32>,
    /// `File › Save`.
    path: String,
    /// A menu-bar item: its title.
    top: Option<String>,
    enabled: bool,
}

/// An item of a classic menu that is open on screen.
struct OpenMenuItem {
    menu: usize,
    position: u32,
    title: String,
    enabled: bool,
}

enum Item {
    Ui(Element),
    Menu(MenuRef),
    OpenMenu(OpenMenuItem),
}

fn item(handle: &Handle) -> anyhow::Result<&Item> {
    handle
        .downcast_ref::<Item>()
        .context("not a Windows element")
}

/// One entry of a classic menu.
struct MenuEntry {
    /// Its place in the menu, separators included.
    position: u32,
    command: u32,
    title: String,
    shortcut: Option<String>,
    submenu: HMENU,
    enabled: bool,
    checked: bool,
}

/// `&Save\tCtrl+S` → (`Save`, `Ctrl+S`).
fn split_menu_text(raw: &str) -> (String, Option<String>) {
    let (title, shortcut) = match raw.split_once('\t') {
        Some((title, shortcut)) => (title, Some(shortcut.trim().to_string())),
        None => (raw, None),
    };
    let mut clean = String::new();
    let mut chars = title.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                clean.push('&');
                chars.next();
            }
            continue;
        }
        clean.push(c);
    }
    (clean.trim().to_string(), shortcut.filter(|s| !s.is_empty()))
}

fn menu_entries(menu: HMENU) -> Vec<MenuEntry> {
    // SAFETY: menu queries; each string buffer is sized by the first call.
    unsafe {
        let count = GetMenuItemCount(menu);
        let mut entries = Vec::new();
        for position in 0..count.max(0) as u32 {
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_STATE | MIIM_ID | MIIM_SUBMENU | MIIM_STRING,
                ..Default::default()
            };
            if GetMenuItemInfoW(menu, position, 1, &mut info) == 0
                || info.fType & MFT_SEPARATOR != 0
                || info.cch == 0
            {
                continue;
            }
            let mut buffer = vec![0u16; info.cch as usize + 1];
            info.dwTypeData = buffer.as_mut_ptr();
            info.cch += 1;
            if GetMenuItemInfoW(menu, position, 1, &mut info) == 0 {
                continue;
            }
            let raw = String::from_utf16_lossy(&buffer[..info.cch as usize]);
            let (title, shortcut) = split_menu_text(&raw);
            if title.is_empty() {
                continue;
            }
            entries.push(MenuEntry {
                position,
                command: info.wID,
                title,
                shortcut,
                submenu: info.hSubMenu,
                enabled: info.fState & MFS_DISABLED == 0,
                checked: info.fState & MFS_CHECKED != 0,
            });
        }
        entries
    }
}

/// The window's classic menu bar, if it has one.
fn menu_bar(window: HWND) -> Option<HMENU> {
    // SAFETY: plain menu queries.
    let menu = unsafe { GetMenu(window) };
    (!menu.is_null() && unsafe { GetMenuItemCount(menu) } > 0).then_some(menu)
}

/// A shortcut as a menu shows it (`Ctrl+Shift+S`, `Strg+S`) is `chord`.
fn shortcut_matches(shown: &str, chord: &Chord) -> bool {
    let normalized: Vec<&str> = shown
        .split('+')
        .map(|part| match part.trim().to_ascii_lowercase().as_str() {
            "strg" => "ctrl",
            "umschalt" | "maj" => "shift",
            "entf" | "suppr" => "del",
            "einfg" => "ins",
            _ => part.trim(),
        })
        .collect();
    let Ok(shown) = Chord::parse(&normalized.join("+")) else {
        return false;
    };
    let same_modifiers = shown.modifiers.len() == chord.modifiers.len()
        && shown.modifiers.iter().all(|m| chord.modifiers.contains(m));
    same_modifiers && shown.key == chord.key
}

/// The classic menu item showing `chord`, with its path.
fn menu_item_for(window: HWND, chord: &Chord) -> Option<(MenuEntry, String)> {
    fn search(
        menu: HMENU,
        path: &mut Vec<String>,
        chord: &Chord,
        depth: usize,
    ) -> Option<(MenuEntry, String)> {
        for entry in menu_entries(menu) {
            path.push(entry.title.clone());
            if !entry.submenu.is_null() {
                if depth < MAX_MENU_DEPTH
                    && let Some(found) = search(entry.submenu, path, chord, depth + 1)
                {
                    return Some(found);
                }
            } else if entry
                .shortcut
                .as_deref()
                .is_some_and(|shown| shortcut_matches(shown, chord))
            {
                let joined = path.join(" › ");
                return Some((entry, joined));
            }
            path.pop();
        }
        None
    }
    search(menu_bar(window)?, &mut Vec::new(), chord, 0)
}

pub(super) fn class_name(window: HWND) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: the buffer's length is passed.
    let len = unsafe { GetClassNameW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn window_title(window: HWND) -> Option<String> {
    let mut buffer = vec![0u16; 512];
    // SAFETY: the buffer's length is passed; for another process's window
    // this reads the stored caption without messaging it.
    let len = unsafe { GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
    let title = String::from_utf16_lossy(&buffer[..len.max(0) as usize]);
    let title = title.trim();
    (!title.is_empty()).then(|| title.to_string())
}

pub(super) fn window_rect(window: HWND) -> Option<RECT> {
    let mut rect = windows_sys::Win32::Foundation::RECT::default();
    // SAFETY: writes the window's rectangle.
    (unsafe { GetWindowRect(window, &mut rect) } != 0).then_some(RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    })
}

/// The window's visible frame, without the invisible resize borders.
fn frame_rect(window: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: DWM writes a RECT of the size passed.
    let status = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    };
    if status == 0 && rect.right > rect.left && rect.bottom > rect.top {
        Some(rect)
    } else {
        window_rect(window)
    }
}

pub(super) fn cloaked(window: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: DWM writes a u32.
    let status = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    };
    status == 0 && cloaked != 0
}

fn minimized(window: HWND) -> bool {
    // SAFETY: a plain window query.
    unsafe { IsIconic(window) != 0 }
}

/// A top-level window an agent could work in.
struct AppWindow {
    hwnd: HWND,
    pid: u32,
    /// A dialog or popup of another window.
    owned: bool,
}

/// The processes with any window at all, shown or not, on this thread's desktop.
pub(super) fn window_owners() -> Vec<u32> {
    all_windows().into_iter().filter_map(window_pid).collect()
}

/// App windows and the processes they belong to.
pub(super) fn open_windows() -> Vec<(HWND, u32)> {
    app_windows().into_iter().map(|w| (w.hwnd, w.pid)).collect()
}

fn all_windows() -> Vec<HWND> {
    unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> i32 {
        // SAFETY: `list` is the Vec below, alive for the enumeration.
        unsafe { (*(list as *mut Vec<HWND>)).push(window) };
        1
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback only pushes onto `all`, which outlives the call.
    unsafe { EnumWindows(Some(collect), &mut all as *mut Vec<HWND> as LPARAM) };
    all
}

/// Visible app windows, front to back.
fn app_windows() -> Vec<AppWindow> {
    let _dpi = DpiScope::enter();
    all_windows()
        .into_iter()
        .filter_map(|hwnd| {
            // SAFETY: plain window queries.
            let (visible, style, owner) = unsafe {
                (
                    IsWindowVisible(hwnd) != 0,
                    GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
                    GetWindow(hwnd, GW_OWNER),
                )
            };
            let passive = style & WS_EX_NOACTIVATE != 0 && !windows_input::held_back(hwnd);
            if !visible || passive || cloaked(hwnd) {
                return None;
            }
            if style & WS_EX_TOOLWINDOW != 0 && owner.is_null() {
                return None;
            }
            if SHELL_CLASSES.contains(&class_name(hwnd).as_str()) {
                return None;
            }
            if !minimized(hwnd) {
                let rect = window_rect(hwnd)?;
                if rect.right - rect.left < MIN_WINDOW_SIDE
                    || rect.bottom - rect.top < MIN_WINDOW_SIDE
                {
                    return None;
                }
            }
            Some(AppWindow {
                hwnd,
                pid: window_pid(hwnd)?,
                owned: !owner.is_null(),
            })
        })
        .collect()
}

/// Running apps with a main window, by pid, front to back.
fn windowed_pids() -> Vec<(u32, usize)> {
    let mut counts: Vec<(u32, usize)> = Vec::new();
    for window in app_windows().into_iter().filter(|w| !w.owned) {
        match counts.iter_mut().find(|(pid, _)| *pid == window.pid) {
            Some((_, n)) => *n += 1,
            None => counts.push((window.pid, 1)),
        }
    }
    counts
}

/// The window an agent works in: the app's frontmost, preferring one that
/// is not minimized.
pub(super) fn main_window(pid: u32) -> Option<HWND> {
    let windows: Vec<HWND> = app_windows()
        .into_iter()
        .filter(|w| w.pid == pid)
        .map(|w| w.hwnd)
        .collect();
    windows
        .iter()
        .copied()
        .find(|w| !minimized(*w))
        .or_else(|| windows.first().copied())
}

fn foreground_pid() -> Option<u32> {
    // SAFETY: plain window queries.
    let window = unsafe { GetForegroundWindow() };
    if window.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    window_pid(if root.is_null() { window } else { root })
}

/// The window that has keyboard focus inside `window`'s thread, which
/// keeps its own focus while it is in the background.
pub(super) fn thread_focus(window: HWND) -> Option<HWND> {
    // SAFETY: plain queries; `info` is sized for the call.
    unsafe {
        let thread = GetWindowThreadProcessId(window, null_mut());
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        (thread != 0 && GetGUIThreadInfo(thread, &mut info) != 0 && !info.hwndFocus.is_null())
            .then_some(info.hwndFocus)
    }
}

/// Chromium keeps its own record of the focused field, but takes keys for it
/// only while its window has the focus within the app. A window that came to
/// the front and was put back has lost it.
fn refocus(app: &AppRef, window: HWND) -> anyhow::Result<()> {
    if has_lost_focus(app.pid as u32)
        && class_name(window).starts_with("Chrome_WidgetWin_")
        && thread_focus(window).is_none()
    {
        windows_input::focus(window)?;
    }
    Ok(())
}

/// A web page opens a list only while it has the focus within its app.
fn focus_page(app: &AppRef) -> anyhow::Result<()> {
    match main_window(app.pid as u32) {
        Some(window)
            if class_name(window).starts_with("Chrome_WidgetWin_")
                && thread_focus(window).is_none() =>
        {
            windows_input::focus(window)
        }
        _ => Ok(()),
    }
}

/// The process that owns `window` (a child window, not a top-level one).
fn owner_pid(window: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: writes the owning process id.
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    pid
}

pub(super) fn post(window: HWND, message: u32, wparam: usize, lparam: isize) -> anyhow::Result<()> {
    // SAFETY: posting a message copies its arguments.
    if unsafe { PostMessageW(window, message, wparam, lparam) } == 0 {
        // SAFETY: reads this thread's last error.
        let error = unsafe { GetLastError() };
        if error == 5 {
            bail!(
                "Windows blocked the message: the app is running as administrator, and Halterio \
                 is not"
            );
        }
        bail!("the message could not be sent (Windows error {error})");
    }
    Ok(())
}

/// A key press as the posted `WM_KEYDOWN`/`WM_KEYUP` pair the app's message
/// loop translates like a real one.
fn post_key(window: HWND, key: Key) -> anyhow::Result<()> {
    let (vk, extended) = virtual_key(key)?;
    // SAFETY: layout lookup.
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as isize;
    let base = 1 | (scan << 16) | if extended { 1 << 24 } else { 0 };
    post(window, WM_KEYDOWN, vk as usize, base)?;
    post(window, WM_KEYUP, vk as usize, base | (1 << 30) | (1 << 31))?;
    // The loop posts the key's character (Enter's CR) behind whatever is
    // already queued; let it through before anything else is sent.
    std::thread::sleep(KEY_SETTLE);
    Ok(())
}

fn post_char(window: HWND, c: char) -> anyhow::Result<()> {
    let mut units = [0u16; 2];
    for unit in c.encode_utf16(&mut units) {
        post(window, WM_CHAR, *unit as usize, 1)?;
    }
    Ok(())
}

/// `SendMessageTimeoutW`, giving up on an app that does not answer.
pub(super) fn send(
    window: HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> anyhow::Result<isize> {
    let mut result = 0usize;
    // SAFETY: the window manager marshals system messages' arguments.
    let answered = unsafe {
        SendMessageTimeoutW(
            window,
            message,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG,
            2_000,
            &mut result,
        )
    };
    if answered == 0 {
        // SAFETY: reads this thread's last error.
        bail!("the app did not answer (Windows error {})", unsafe {
            GetLastError()
        });
    }
    Ok(result as isize)
}

/// Put a window that just opened under the one the user is in. Without the
/// focus it would still open on top of it.
fn place_below(app: &AppRef, front: HWND) {
    let Some(window) = main_window(app.pid as u32) else {
        return;
    };
    // SAFETY: plain window calls that do not wait for the app.
    unsafe {
        if front.is_null() || window == front || GetForegroundWindow() == window {
            return;
        }
        // Next to a window that is always on top, it would become one too.
        let topmost = GetWindowLongPtrW(front, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
        SetWindowPos(
            window,
            if topmost { HWND_BOTTOM } else { front },
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );
    }
}

/// A covered browser window, kept drawing while a step runs.
fn drawn(window: HWND) -> Option<Lifted> {
    let held = HELD.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((_, drawn)) = held
        && drawn.window() == window
    {
        return Some(drawn);
    }
    class_name(window)
        .starts_with("Chrome_WidgetWin_")
        .then(|| Lifted::to_be_drawn(window))
        .flatten()
}

/// Chromium closes its menus and lists once its window is covered again. If
/// the step opened one, the window stays up for the next step, unseen.
fn done_drawing(drawn: Option<Lifted>) {
    let Some(drawn) = drawn else { return };
    // The page gets this long to react, too.
    let started = Instant::now();
    while windows_popups::open(drawn.window()).is_empty() {
        if started.elapsed() >= REACTS {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let since = Instant::now();
    *HELD.lock().unwrap_or_else(|e| e.into_inner()) = Some((since, drawn));
    std::thread::spawn(move || {
        std::thread::sleep(MENU_WAITS);
        let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        if held.as_ref().is_some_and(|(at, _)| *at == since) {
            *held = None;
        }
    });
}

/// The window kept up for its open menu, and since when.
static HELD: Mutex<Option<(Instant, Lifted)>> = Mutex::new(None);

/// Wait a moment for a list or menu to be open, so the next state shows it.
fn opened(app: &AppRef, element: &Element, expand: &IUIAutomationExpandCollapsePattern) {
    let started = Instant::now();
    // SAFETY: a property read on a live pattern.
    while unsafe { expand.CurrentExpandCollapseState() } == Ok(ExpandCollapseState_Collapsed)
        && started.elapsed() < Duration::from_secs(1)
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    // A list opens in a window of its own, a little later.
    if element.role() == "comboBox"
        && let Some(window) = main_window(app.pid as u32)
    {
        while windows_popups::open(window).is_empty() && started.elapsed() < Duration::from_secs(1)
        {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

/// Edit messages, which the window manager marshals between processes.
const EM_SETSEL: u32 = 0x00B1;
const EM_REPLACESEL: u32 = 0x00C2;
const ES_READONLY: u32 = 0x0800;

/// A classic edit or rich edit control, or a Windows Forms text box.
fn text_control(window: HWND) -> bool {
    let class = class_name(window).to_ascii_lowercase();
    class == "edit" || class.starts_with("richedit") || class.starts_with("windowsforms10.edit")
}

/// Replace the text of a classic edit control with edit messages, which
/// leave its window where it is (UI Automation's route for these controls
/// activates it) and notify the app as typing would. `None` when the
/// element is not such a control.
fn win32_text(element: &Element, value: &str) -> Option<anyhow::Result<String>> {
    let field = element.window().filter(|w| text_control(*w))?;
    Some((|| {
        // SAFETY: a plain window query.
        let style = unsafe { GetWindowLongPtrW(field, GWL_STYLE) } as u32;
        ensure!(
            style & ES_READONLY == 0,
            "{} is read-only",
            element.describe()
        );
        let text = wide(value);
        send(field, EM_SETSEL, 0, -1)?;
        // wparam 1: the replacement can be undone.
        send(field, EM_REPLACESEL, 1, text.as_ptr() as isize)?;
        Ok(format!("Set {}", element.describe()))
    })())
}

/// `BS_*` button types.
const BS_TYPE_MASK: u32 = 0x0F;
const BS_AUTOCHECKBOX: u32 = 3;
const BS_AUTO3STATE: u32 = 6;
const BS_GROUPBOX: u32 = 7;
const BS_AUTORADIOBUTTON: u32 = 9;

/// The type of a classic button. Windows Forms buttons are left to their
/// own accessibility, which acts in the app: they draw and click themselves
/// and ignore the parent notification.
fn button_type(window: HWND) -> Option<u32> {
    class_name(window)
        .eq_ignore_ascii_case("Button")
        // SAFETY: a plain window query.
        .then(|| unsafe { GetWindowLongPtrW(window, GWL_STYLE) } as u32 & BS_TYPE_MASK)
}

/// Click a classic Win32 button the way it notifies its parent, which
/// leaves the window where it is: UI Automation's own route for these
/// controls brings the window to the front. `wanted` sets a check box or
/// radio button instead of flipping it. `None` when the element is not such
/// a button.
fn win32_button(element: &Element, wanted: Option<bool>) -> Option<anyhow::Result<String>> {
    let button = element.window()?;
    let kind = button_type(button).filter(|kind| *kind != BS_GROUPBOX)?;
    Some((|| {
        // SAFETY: plain window queries.
        let (enabled, parent, id) = unsafe {
            (
                IsWindowEnabled(button) != 0,
                GetAncestor(button, GA_PARENT),
                GetDlgCtrlID(button) as usize & 0xFFFF,
            )
        };
        ensure!(enabled, "{} is disabled right now", element.describe());
        ensure!(
            !parent.is_null(),
            "{} has no parent window",
            element.describe()
        );
        let current = element
            .pattern::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            // SAFETY: a property read on a live pattern.
            .and_then(|toggle| unsafe { toggle.CurrentToggleState() }.ok());
        if let (Some(on), Some(state)) = (wanted, current)
            && (state == ToggleState_On) == on
            && state != ToggleState_Indeterminate
        {
            return Ok(format!(
                "{} is already {}",
                element.describe(),
                if on { "on" } else { "off" }
            ));
        }
        let how = match kind {
            BS_AUTOCHECKBOX | BS_AUTO3STATE => {
                // BST_UNCHECKED, BST_CHECKED, BST_INDETERMINATE.
                let next = match wanted {
                    Some(on) => on as usize,
                    None if current == Some(ToggleState_Off) => 1,
                    None if current == Some(ToggleState_On) && kind == BS_AUTO3STATE => 2,
                    None => 0,
                };
                post(button, BM_SETCHECK, next, 0)?;
                format!(
                    "{} {}",
                    ["Unchecked", "Checked", "Set to mixed"][next],
                    element.describe()
                )
            }
            BS_AUTORADIOBUTTON => {
                ensure!(
                    wanted != Some(false),
                    "a radio button is cleared by choosing another one in its group"
                );
                // Clear the rest of its group, as a click would.
                // SAFETY: plain window queries.
                let mut sibling = unsafe { GetNextDlgGroupItem(parent, button, 0) };
                for _ in 0..64 {
                    if sibling.is_null() || sibling == button {
                        break;
                    }
                    if button_type(sibling) == Some(BS_AUTORADIOBUTTON) {
                        post(sibling, BM_SETCHECK, 0, 0)?;
                    }
                    sibling = unsafe { GetNextDlgGroupItem(parent, sibling, 0) };
                }
                post(button, BM_SETCHECK, 1, 0)?;
                format!("Chose {}", element.describe())
            }
            _ => format!("Pressed {}", element.describe()),
        };
        post(
            parent,
            WM_COMMAND,
            id | ((BN_CLICKED as usize) << 16),
            button as isize,
        )?;
        Ok(how)
    })())
}

/// The window, as the snapshot saw it, for mapping image points back to it.
struct WindowInfo {
    hwnd: usize,
    /// The captured region in physical screen pixels.
    frame: RECT,
    /// Each listed element's bounds, parallel to the snapshot's elements.
    bounds: Vec<Option<RECT>>,
    /// The window, then the popups open over it, back to front.
    layers: Vec<Layer>,
}

/// One window of the app and the elements drawn in it.
struct Layer {
    hwnd: usize,
    rect: RECT,
    /// Its first element; it has those up to the next layer's first.
    first: usize,
}

impl WindowInfo {
    fn of(snapshot: &Snapshot) -> anyhow::Result<&WindowInfo> {
        snapshot
            .window
            .as_ref()
            .and_then(|w| w.downcast_ref::<WindowInfo>())
            .context("this state has no window")
    }

    fn on_screen(&self, fx: f64, fy: f64) -> POINT {
        POINT {
            x: self.frame.left + (fx * (self.frame.right - self.frame.left) as f64) as i32,
            y: self.frame.top + (fy * (self.frame.bottom - self.frame.top) as f64) as i32,
        }
    }

    /// The layer shown at a screen point, and the last element it can have.
    fn layer_at(&self, at: POINT) -> Option<(&Layer, usize)> {
        let index = self
            .layers
            .iter()
            .rposition(|layer| contains(&layer.rect, at.x, at.y))?;
        let end = self
            .layers
            .get(index + 1)
            .map_or(self.bounds.len(), |next| next.first);
        Some((&self.layers[index], end))
    }

    /// The deepest, latest element at a screen point: later elements are
    /// drawn over earlier ones.
    fn element_at(&self, at: POINT) -> Option<usize> {
        let (layer, end) = self.layer_at(at)?;
        (layer.first..end)
            .rev()
            .find(|i| self.bounds[*i].is_some_and(|r| contains(&r, at.x, at.y)))
    }

    /// The window and screen point `place` stands for.
    fn locate(&self, snapshot: &Snapshot, place: Place) -> anyhow::Result<(HWND, POINT)> {
        let index = match place {
            Place::Point { fx, fy } => {
                let at = self.on_screen(fx, fy);
                let (layer, _) = self
                    .layer_at(at)
                    .context("that point is outside the window")?;
                return Ok((layer.hwnd as HWND, at));
            }
            Place::Element(index) => index,
        };
        let Item::Ui(element) = item(&snapshot.elements[index])? else {
            bail!("a menu item takes only a plain click");
        };
        let layer = self
            .layers
            .iter()
            .rfind(|layer| layer.first <= index)
            .context("the element has no window")?;
        // SAFETY: a property read on a live element.
        let now = unsafe { element.0.CurrentBoundingRectangle() }
            .ok()
            .filter(|r| r.right > r.left && r.bottom > r.top)
            .or(self.bounds[index])
            .map(|r| RECT {
                left: r.left.max(layer.rect.left),
                top: r.top.max(layer.rect.top),
                right: r.right.min(layer.rect.right),
                bottom: r.bottom.min(layer.rect.bottom),
            })
            .filter(|r| r.right > r.left && r.bottom > r.top)
            .with_context(|| {
                format!(
                    "{} is not in view; scroll to it and look again",
                    element.describe()
                )
            })?;
        Ok((
            layer.hwnd as HWND,
            POINT {
                x: (now.left + now.right) / 2,
                y: (now.top + now.bottom) / 2,
            },
        ))
    }
}

/// The window's rectangle in its own DPI context: unscaled pixels for a
/// window the system scales up on screen.
fn own_rect(window: HWND) -> Option<RECT> {
    // SAFETY: switches this thread's DPI context for one query and back.
    unsafe {
        let previous = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(window));
        let rect = window_rect(window);
        if !previous.is_null() {
            SetThreadDpiAwarenessContext(previous);
        }
        rect
    }
}

/// `PrintWindow` of `window`, cropped to its visible frame, and that frame
/// in physical screen pixels.
///
/// A window that is not per-monitor DPI aware is scaled up on screen but
/// draws at its own size, so it is captured at that size and cropped to its
/// frame scaled the same way; image points still map through the physical
/// frame.
fn print_window(window: HWND) -> Result<(Rgba, RECT), String> {
    let _dpi = DpiScope::enter();
    if minimized(window) {
        return Err("the window is minimized".into());
    }
    let outer = window_rect(window).ok_or("the window has no size")?;
    let frame = frame_rect(window).unwrap_or(outer);
    let own = own_rect(window).unwrap_or(outer);
    let (width, height) = (own.right - own.left, own.bottom - own.top);
    let (outer_width, outer_height) = (outer.right - outer.left, outer.bottom - outer.top);
    if width <= 0 || height <= 0 || outer_width <= 0 || outer_height <= 0 {
        return Err("the window has no size".into());
    }
    let (scale_x, scale_y) = (
        width as f64 / outer_width as f64,
        height as f64 / outer_height as f64,
    );
    // SAFETY: every handle is owned by `gdi`; the bitmap is deselected
    // before its pixels are read.
    let pixels = unsafe {
        let mut gdi = Gdi {
            screen: GetDC(null_mut()),
            memory: null_mut(),
            bitmap: null_mut(),
        };
        if gdi.screen.is_null() {
            return Err("cannot open the screen device context".into());
        }
        gdi.memory = CreateCompatibleDC(gdi.screen);
        gdi.bitmap = CreateCompatibleBitmap(gdi.screen, width, height);
        if gdi.memory.is_null() || gdi.bitmap.is_null() {
            return Err("cannot allocate the capture bitmap".into());
        }
        let original = SelectObject(gdi.memory, gdi.bitmap);
        let drawn = PrintWindow(window, gdi.memory, PW_RENDERFULLCONTENT);
        SelectObject(gdi.memory, original);
        if drawn == 0 {
            return Err("Windows could not draw the window".into());
        }
        gdi.pixels(width, height).map_err(|e| format!("{e:#}"))?
    };
    let frame = RECT {
        left: frame.left.clamp(outer.left, outer.right),
        top: frame.top.clamp(outer.top, outer.bottom),
        right: frame.right.clamp(outer.left, outer.right),
        bottom: frame.bottom.clamp(outer.top, outer.bottom),
    };
    let scaled = |at: i32, origin: i32, scale: f64, end: i32| {
        (((at - origin) as f64 * scale).round() as i32).clamp(0, end)
    };
    let left = scaled(frame.left, outer.left, scale_x, width);
    let top = scaled(frame.top, outer.top, scale_y, height);
    let right = scaled(frame.right, outer.left, scale_x, width).max(left);
    let bottom = scaled(frame.bottom, outer.top, scale_y, height).max(top);
    if right - left <= 0 || bottom - top <= 0 {
        return Ok((pixels, outer));
    }
    let row = width as usize * 4;
    let mut data = Vec::with_capacity((right - left) as usize * (bottom - top) as usize * 4);
    for y in top..bottom {
        let start = y as usize * row + left as usize * 4;
        data.extend_from_slice(&pixels.data[start..start + (right - left) as usize * 4]);
    }
    let cropped = Rgba::new((right - left) as u32, (bottom - top) as u32, data)
        .map_err(|e| format!("{e:#}"))?;
    Ok((cropped, frame))
}

/// `window`'s pixels and where they are on screen, even while covered.
fn capture_window(window: HWND) -> Result<(Rgba, RECT), String> {
    let printed = print_window(window);
    if minimized(window) || matches!(&printed, Ok((pixels, _)) if !windows_capture::blank(pixels)) {
        return printed;
    }
    // Drawn straight to the GPU: ask the compositor for it.
    match (windows_capture::capture(window), frame_rect(window)) {
        (Ok(pixels), Some(frame)) => Ok((pixels, frame)),
        _ => printed,
    }
}

/// [`capture_window`] with the app's open popups drawn on it.
fn capture_app(window: HWND) -> Result<(Rgba, RECT), String> {
    let _dpi = DpiScope::enter();
    let (mut pixels, frame) = capture_window(window)?;
    let at_screen_scale = |pixels: &Rgba, rect: &RECT| {
        pixels.width as i32 == rect.right - rect.left
            && pixels.height as i32 == rect.bottom - rect.top
    };
    if at_screen_scale(&pixels, &frame) {
        for (popup, _) in windows_popups::open(window) {
            if let Ok((drawn, rect)) = capture_window(popup)
                && at_screen_scale(&drawn, &rect)
            {
                windows_popups::overlay(&mut pixels, &frame, &drawn, &rect);
            }
        }
    }
    Ok((pixels, frame))
}

/// Bring a minimized window back behind all others, without activating it:
/// a minimized window draws nothing and hides its elements.
fn unminimize(window: HWND) {
    if !minimized(window) {
        return;
    }
    // SAFETY: plain window calls that do not wait for the app.
    unsafe {
        ShowWindowAsync(window, SW_SHOWNOACTIVATE);
        SetWindowPos(
            window,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );
    }
    let started = Instant::now();
    while minimized(window) && started.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(30));
    }
    // It draws itself afresh.
    std::thread::sleep(Duration::from_millis(250));
}

fn intersects(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

fn contains(rect: &RECT, x: i32, y: i32) -> bool {
    rect.left <= x && x < rect.right && rect.top <= y && y < rect.bottom
}

struct Walk {
    nodes: Vec<Node>,
    elements: Vec<Handle>,
    bounds: Vec<Option<RECT>>,
    omitted: usize,
    /// Elements wholly outside it are scrolled out of view: not listed.
    visible: Option<RECT>,
    deadline: Instant,
    /// The window has a classic menu, listed from the menu itself.
    classic_menu: bool,
    /// Set when the whole subtree could not be cached at once: each
    /// element's children are fetched with this request instead.
    per_level: Option<IUIAutomationCacheRequest>,
}

impl Walk {
    fn full(&self) -> bool {
        self.nodes.len() >= MAX_NODES || Instant::now() >= self.deadline
    }

    fn push(&mut self, node: Node, item: Item, bounds: Option<RECT>) {
        self.nodes.push(node);
        self.elements.push(Arc::new(item));
        self.bounds.push(bounds);
    }

    fn children(&self, element: &IUIAutomationElement) -> Vec<IUIAutomationElement> {
        // SAFETY: cache reads and, per level, one cache build per element.
        unsafe {
            let array = match &self.per_level {
                Some(request) => element
                    .BuildUpdatedCache(request)
                    .and_then(|e| e.GetCachedChildren()),
                None => element.GetCachedChildren(),
            };
            let Ok(array) = array else {
                return Vec::new();
            };
            let len = array.Length().unwrap_or(0);
            (0..len).filter_map(|i| array.GetElement(i).ok()).collect()
        }
    }

    fn visit(&mut self, element: &IUIAutomationElement, depth: usize, in_title_bar: bool) {
        if self.full() {
            self.omitted += 1;
            return;
        }
        if depth > MAX_DEPTH {
            return;
        }
        // SAFETY: reads of properties and patterns the request cached.
        let (role, label, bounds, enabled, focused, secure) = unsafe {
            (
                role(element.CachedControlType().unwrap_or_default()),
                one_line(&text(element.CachedName())),
                element.CachedBoundingRectangle().ok(),
                element.CachedIsEnabled().map_or(true, |b| b.as_bool()),
                element.CachedHasKeyboardFocus().is_ok_and(|b| b.as_bool()),
                element.CachedIsPassword().is_ok_and(|b| b.as_bool()),
            )
        };
        if SKIPPED_ROLES.contains(&role) {
            return;
        }
        // The title bar's system menu, and a classic menu bar listed from the
        // menu itself.
        if role == "menuBar"
            && (self.classic_menu
                || in_title_bar
                // SAFETY: a property the request cached.
                || text(unsafe { element.CachedAutomationId() }) == "SystemMenuBar")
        {
            return;
        }
        let bounds = bounds.filter(|r| r.right > r.left && r.bottom > r.top);
        if let (Some(visible), Some(rect)) = (&self.visible, &bounds)
            && !intersects(rect, visible)
        {
            return;
        }
        let invoke = cached::<IUIAutomationInvokePattern>(element, UIA_InvokePatternId).is_some();
        let value_pattern = cached::<IUIAutomationValuePattern>(element, UIA_ValuePatternId);
        let range = cached::<IUIAutomationRangeValuePattern>(element, UIA_RangeValuePatternId);
        let toggle = cached::<IUIAutomationTogglePattern>(element, UIA_TogglePatternId);
        let selection =
            cached::<IUIAutomationSelectionItemPattern>(element, UIA_SelectionItemPatternId);
        let expand =
            cached::<IUIAutomationExpandCollapsePattern>(element, UIA_ExpandCollapsePatternId);
        // SAFETY: cached pattern properties.
        let (toggle_state, selected, expand_state) = unsafe {
            (
                toggle.as_ref().and_then(|t| t.CachedToggleState().ok()),
                selection
                    .as_ref()
                    .and_then(|s| s.CachedIsSelected().ok())
                    .is_some_and(|b| b.as_bool()),
                expand
                    .as_ref()
                    .and_then(|e| e.CachedExpandCollapseState().ok()),
            )
        };
        let value = if secure || VALUELESS_ROLES.contains(&role) {
            None
        } else {
            // SAFETY: cached pattern properties.
            unsafe {
                value_pattern
                    .as_ref()
                    // Rich edit controls end lines with a bare CR.
                    .map(|v| {
                        text(v.CachedValue())
                            .replace("\r\n", "\n")
                            .replace('\r', "\n")
                    })
                    .filter(|v| !v.is_empty())
                    .or_else(|| {
                        range.as_ref().and_then(|r| r.CachedValue().ok()).map(|v| {
                            if v.fract() == 0.0 {
                                format!("{v:.0}")
                            } else {
                                format!("{v:.3}")
                            }
                        })
                    })
                    .or_else(|| {
                        toggle_state.map(|state| {
                            if state == ToggleState_On {
                                "on"
                            } else if state == ToggleState_Off {
                                "off"
                            } else {
                                "mixed"
                            }
                            .to_string()
                        })
                    })
            }
        };
        let mut actions = Vec::new();
        if let Some(state) = expand_state {
            if state == ExpandCollapseState_Collapsed {
                actions.push("expand".to_string());
            } else if state != ExpandCollapseState_LeafNode {
                actions.push("collapse".to_string());
            }
        }
        if invoke && toggle.is_some() {
            actions.push("toggle".into());
        }
        if invoke && selection.is_some() {
            actions.push("select".into());
        }
        let quiet = QUIET_ROLES.contains(&role)
            && label.is_empty()
            && value.as_deref().is_none_or(str::is_empty);
        let actionable = invoke || toggle.is_some() || selection.is_some();
        let listed = LISTED_ROLES.contains(&role)
            || !label.is_empty()
            || value.as_deref().is_some_and(|v| !v.is_empty())
            || actionable;
        let children_depth = if listed && (actionable || !quiet) {
            self.push(
                Node {
                    depth,
                    role: if role.is_empty() { "element" } else { role }.into(),
                    label,
                    value,
                    enabled,
                    focused,
                    selected,
                    secure,
                    actions,
                },
                Item::Ui(Element(element.clone())),
                bounds,
            );
            depth + 1
        } else {
            depth
        };
        for child in self.children(element) {
            self.visit(&child, children_depth, in_title_bar || role == "titleBar");
        }
    }

    /// An open popup and what it offers.
    fn popup(&mut self, window: HWND, rect: RECT) {
        if self.full() {
            return;
        }
        let node = |depth, role: &str, label: String| Node {
            depth,
            role: role.into(),
            label,
            enabled: true,
            ..Node::default()
        };
        if let Some(menu) = windows_popups::menu_of(window) {
            let Ok(root) = automation().and_then(|a| {
                // SAFETY: an element lookup on a live client.
                Ok(unsafe { a.ElementFromHandle(UiaHwnd(window)) }?)
            }) else {
                return;
            };
            self.push(
                node(0, "popup", "open menu".into()),
                Item::Ui(Element(root)),
                Some(rect),
            );
            for entry in menu_entries(menu) {
                let mut bounds = RECT::default();
                // SAFETY: writes one rectangle.
                let known = unsafe {
                    GetMenuItemRect(null_mut(), menu, entry.position, (&raw mut bounds).cast())
                } != 0;
                let label = match &entry.shortcut {
                    Some(shortcut) => format!("{} ({shortcut})", entry.title),
                    None => entry.title.clone(),
                };
                self.push(
                    Node {
                        enabled: entry.enabled,
                        selected: entry.checked,
                        actions: (!entry.submenu.is_null())
                            .then(|| "opens a submenu".to_string())
                            .into_iter()
                            .collect(),
                        ..node(1, "menuItem", label)
                    },
                    Item::OpenMenu(OpenMenuItem {
                        menu: window as usize,
                        position: entry.position,
                        title: entry.title,
                        enabled: entry.enabled,
                    }),
                    known.then_some(bounds),
                );
            }
            return;
        }
        // SAFETY: a cache build on a live element.
        let cached = automation().and_then(|a| unsafe {
            Ok(a.ElementFromHandle(UiaHwnd(window))?
                .BuildUpdatedCache(&cache_request(TreeScope_Subtree)?)?)
        });
        let Ok(cached) = cached else {
            return;
        };
        self.push(
            node(0, "popup", String::new()),
            Item::Ui(Element(cached.clone())),
            Some(rect),
        );
        self.visible = Some(rect);
        self.per_level = None;
        self.visit(&cached, 1, false);
    }

    /// The menu `menu`, with every submenu, under `path`.
    fn menu(&mut self, window: HWND, menu: HMENU, path: &[String], depth: usize) {
        for entry in menu_entries(menu) {
            if self.full() {
                self.omitted += 1;
                return;
            }
            let mut item_path = path.to_vec();
            item_path.push(entry.title.clone());
            let label = match &entry.shortcut {
                Some(shortcut) => format!("{} ({shortcut})", entry.title),
                None => entry.title.clone(),
            };
            self.push(
                Node {
                    depth,
                    role: "menuItem".into(),
                    label,
                    enabled: entry.enabled,
                    selected: entry.checked,
                    ..Node::default()
                },
                Item::Menu(MenuRef {
                    window: window as usize,
                    command: entry.submenu.is_null().then_some(entry.command),
                    path: item_path.join(" › "),
                    top: None,
                    enabled: entry.enabled,
                }),
                None,
            );
            if !entry.submenu.is_null() && depth < MAX_MENU_DEPTH {
                self.menu(window, entry.submenu, &item_path, depth + 1);
            }
        }
    }
}

fn cache_request(scope: TreeScope) -> anyhow::Result<IUIAutomationCacheRequest> {
    let automation = automation()?;
    // SAFETY: building a cache request on a live client.
    unsafe {
        let request = automation.CreateCacheRequest()?;
        for property in PROPERTIES {
            request.AddProperty(*property)?;
        }
        for pattern in PATTERNS {
            request.AddPattern(*pattern)?;
        }
        request.SetTreeScope(scope)?;
        Ok(request)
    }
}

/// An app that can be launched: its executable and who it is.
pub(super) struct Installed {
    pub(super) executable: PathBuf,
    pub(super) target: TargetApp,
}

fn installed_target(name: Option<String>, executable: &Path) -> TargetApp {
    let id = executable
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    let name = name
        .or_else(|| file_description(executable))
        .or_else(|| {
            executable
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    TargetApp {
        own: id.as_deref().is_some_and(halterio_executable),
        name,
        id,
    }
}

/// Programs that run scripts, commands or installers rather than being an
/// app to use: never started, whatever they are called.
const NOT_LAUNCHED: &[&str] = &[
    "wscript.exe",
    "cscript.exe",
    "mshta.exe",
    "rundll32.exe",
    "regsvr32.exe",
    "msiexec.exe",
    "cmstp.exe",
    "installutil.exe",
    "msbuild.exe",
    "forfiles.exe",
    "schtasks.exe",
    "reg.exe",
    "regedit.exe",
    "sc.exe",
    "certutil.exe",
    "bitsadmin.exe",
    "wmic.exe",
    "git-bash.exe",
];

/// An executable that may be started: an `.exe` that is not a script host
/// or installer. Terminals are refused later by the protected-app rules.
fn launchable(executable: &Path) -> bool {
    let is_exe = executable
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    let host = executable.file_name().is_some_and(|name| {
        NOT_LAUNCHED
            .iter()
            .any(|n| name.to_string_lossy().eq_ignore_ascii_case(n))
    });
    // Store app aliases are reparse points that do not open as files.
    is_exe && !host && std::fs::symlink_metadata(executable).is_ok()
}

/// The local path a shell link points at (MS-SHLLINK `LinkInfo`), if any.
fn link_target(link: &Path) -> Option<PathBuf> {
    let data = std::fs::read(link).ok()?;
    let u16_at = |at: usize| -> Option<usize> {
        Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?) as usize)
    };
    let u32_at = |at: usize| -> Option<usize> {
        Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize)
    };
    const HEADER: usize = 0x4C;
    if u32_at(0)? != HEADER {
        return None;
    }
    let flags = u32_at(0x14)?;
    let mut info = HEADER;
    if flags & 0x1 != 0 {
        // HasLinkTargetIDList
        info += 2 + u16_at(info)?;
    }
    if flags & 0x2 == 0 || u32_at(info + 8)? & 0x1 == 0 {
        // No LinkInfo, or no local base path.
        return None;
    }
    let path = if u32_at(info + 4)? >= 0x24 {
        let start = info + u32_at(info + 0x1C)?;
        let units: Vec<u16> = data
            .get(start..)?
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|unit| *unit != 0)
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        let start = info + u32_at(info + 0x10)?;
        let bytes: Vec<u8> = data
            .get(start..)?
            .iter()
            .copied()
            .take_while(|b| *b != 0)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// A Start menu shortcut named `name`.
fn start_menu_link(name: &str) -> Option<PathBuf> {
    fn search(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
        let mut subdirs = Vec::new();
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                subdirs.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                && path
                    .file_stem()
                    .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(name))
            {
                return Some(path);
            }
        }
        if depth == 0 {
            return None;
        }
        subdirs.iter().find_map(|dir| search(dir, name, depth - 1))
    }
    let roots = [("APPDATA", false), ("ProgramData", true)];
    roots.iter().find_map(|(var, _)| {
        let base = std::env::var_os(var)?;
        search(
            &PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs"),
            name,
            3,
        )
    })
}

/// `name.exe` from the App Paths registry key.
fn app_path(name: &str) -> Option<PathBuf> {
    let key = wide(format!(
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\{name}.exe"
    ));
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .find_map(|root| {
            let mut buffer = vec![0u16; 1024];
            let mut size = (buffer.len() * 2) as u32;
            // SAFETY: the buffer's size in bytes is passed.
            let status = unsafe {
                RegGetValueW(
                    root,
                    key.as_ptr(),
                    std::ptr::null(),
                    RRF_RT_REG_SZ,
                    null_mut(),
                    buffer.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            if status != 0 {
                return None;
            }
            let len = (size as usize / 2).saturating_sub(1);
            let path = String::from_utf16_lossy(&buffer[..len]);
            let path = PathBuf::from(path.trim().trim_matches('"'));
            path.is_file().then_some(path)
        })
}

/// `name.exe` among the system's own programs (the Windows and System32
/// folders) and Store app aliases. Not `PATH` or the working directory,
/// where anyone can put an executable.
fn system_executable(name: &str) -> Option<PathBuf> {
    let windows = std::env::var_os("SystemRoot").map(PathBuf::from)?;
    let aliases = std::env::var_os("LOCALAPPDATA")
        .map(|dir| PathBuf::from(dir).join(r"Microsoft\WindowsApps"));
    [Some(windows.join("System32")), Some(windows), aliases]
        .into_iter()
        .flatten()
        .map(|dir| dir.join(format!("{name}.exe")))
        .find(|path| std::fs::symlink_metadata(path).is_ok())
}

/// An installed app by name: a Start menu shortcut, an App Paths entry or a
/// system program. Never a path: an agent could otherwise start any file it
/// can write, outside its sandbox. A shortcut's target is started without
/// the shortcut's arguments.
fn installed(query: &str) -> Option<Installed> {
    let query = query.trim();
    if query.is_empty() || query.contains(['\\', '/', ':']) || query.contains("..") {
        return None;
    }
    let name = query
        .strip_suffix(".exe")
        .or_else(|| query.strip_suffix(".EXE"))
        .unwrap_or(query);
    let (display, executable) = match start_menu_link(name) {
        Some(link) => (
            link.file_stem().map(|s| s.to_string_lossy().into_owned()),
            link_target(&link)?,
        ),
        None => (None, app_path(name).or_else(|| system_executable(name))?),
    };
    launchable(&executable).then(|| Installed {
        target: installed_target(display, &executable),
        executable,
    })
}

/// Start an executable (checked by [`launchable`]) without arguments and
/// without activating it, as the shell would; returns the new process when
/// there is one.
fn shell_open(executable: &Path) -> anyhow::Result<Option<u32>> {
    let file = wide(executable);
    let verb = wide("open");
    // The shell expects a single-threaded apartment, so this runs on a
    // thread of its own rather than one UI Automation uses.
    std::thread::spawn(move || -> Result<Option<u32>, String> {
        // SAFETY: the thread enters and leaves its own apartment; `info`
        // points at `verb` and `file`, which outlive the call.
        unsafe {
            let entered = CoInitializeEx(
                None,
                COINIT(COINIT_APARTMENTTHREADED.0 | COINIT_DISABLE_OLE1DDE.0),
            )
            .is_ok();
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
                lpVerb: verb.as_ptr(),
                lpFile: file.as_ptr(),
                nShow: SW_SHOWNOACTIVATE,
                ..Default::default()
            };
            let ok = ShellExecuteExW(&mut info) != 0;
            let error = GetLastError();
            let pid = if info.hProcess.is_null() {
                None
            } else {
                let pid = GetProcessId(info.hProcess);
                CloseHandle(info.hProcess);
                (pid != 0).then_some(pid)
            };
            if entered {
                CoUninitialize();
            }
            if ok {
                Ok(pid)
            } else {
                Err(format!("Windows could not start it (error {error})"))
            }
        }
    })
    .join()
    .map_err(|_| anyhow!("the launch thread panicked"))?
    .map_err(|e| anyhow!(e))
}

fn matches(app: &TargetApp, query: &str) -> bool {
    let query = query.trim();
    let bare = query
        .strip_suffix(".exe")
        .or_else(|| query.strip_suffix(".EXE"))
        .unwrap_or(query);
    app.name.eq_ignore_ascii_case(query)
        || app.id.as_deref().is_some_and(|id| {
            id.eq_ignore_ascii_case(query)
                || id
                    .rsplit_once('.')
                    .is_some_and(|(stem, _)| stem.eq_ignore_ascii_case(bare))
        })
}

/// Apps with a window on this thread's desktop.
fn windowed_apps() -> impl Iterator<Item = AppRef> {
    windowed_pids().into_iter().map(|(pid, _)| AppRef {
        target: app_for_pid(pid),
        pid: pid as i32,
    })
}

/// The app called `query`, if it has a window on this thread's desktop.
pub(super) fn running(query: &str) -> Option<AppRef> {
    windowed_apps().find(|app| matches(&app.target, query))
}

pub(super) fn app_pids() -> HashSet<u32> {
    windowed_pids().into_iter().map(|(pid, _)| pid).collect()
}

pub(super) fn find_installed(query: &str) -> anyhow::Result<Installed> {
    installed(query).with_context(|| {
        format!(
            "No running app or installed app is called \"{query}\". Use list_apps; Store apps \
             that are not running can be opened from Start with the whole-screen tools."
        )
    })
}

/// An app that was started and has yet to show its window.
pub(super) struct Launch<'a> {
    query: &'a str,
    install: &'a Installed,
    /// Apps with a window before, on the user's desktop.
    before: HashSet<u32>,
    /// The window the user was in, as an address.
    front: usize,
    /// The process that was started, if there is one.
    pub(super) child: Option<u32>,
}

impl<'a> Launch<'a> {
    /// To call before the app is started.
    pub(super) fn prepare(query: &'a str, install: &'a Installed) -> Self {
        Launch {
            query,
            install,
            before: app_pids(),
            // SAFETY: a plain window query.
            front: unsafe { GetForegroundWindow() } as usize,
            child: None,
        }
    }

    /// The started app, once it has a window on this thread's desktop, where
    /// the apps in `before` already had one.
    pub(super) fn found(&self, before: &HashSet<u32>) -> Option<AppRef> {
        let fresh: Vec<AppRef> = windowed_apps()
            .filter(|app| !before.contains(&(app.pid as u32)))
            .collect();
        let ours = fresh.iter().find(|app| {
            let pid = app.pid as u32;
            let same_file = executable(pid).is_some_and(|path| {
                path.as_os_str()
                    .eq_ignore_ascii_case(self.install.executable.as_os_str())
            });
            Some(pid) == self.child
                || same_file
                || matches(&app.target, self.query)
                || matches(&app.target, &self.install.target.name)
        });
        // A launcher (`calc.exe`) hands over to another process and exits;
        // then the one new app is the one it started.
        let launcher_gone = self.child.is_none_or(|pid| executable(pid).is_none());
        let handed_over = (launcher_gone && fresh.len() == 1).then(|| &fresh[0]);
        ours.or(handed_over).cloned()
    }

    /// Wait for its window, on the user's desktop or where `elsewhere` finds
    /// it. On the user's, it stays behind the window they are in.
    pub(super) fn wait(
        &self,
        elsewhere: impl Fn(&Self) -> Option<AppRef>,
    ) -> anyhow::Result<AppRef> {
        let front = self.front as HWND;
        let started = Instant::now();
        while started.elapsed() < LAUNCH_TIMEOUT {
            std::thread::sleep(Duration::from_millis(250));
            if let Some(app) = elsewhere(self) {
                return Ok(app);
            }
            if let Some(app) = self.found(&self.before) {
                // Give the first window a moment to fill in. Many apps come
                // to the front as they start, some a while after their window
                // shows; the user stays where they were.
                let shown = Instant::now();
                let mut put_back = false;
                let watch = Front::of(&app, front);
                place_below(&app, front);
                while shown.elapsed() < LAUNCH_SETTLES
                    && !(put_back && shown.elapsed() > LAUNCH_SETTLES / 3)
                {
                    std::thread::sleep(Duration::from_millis(50));
                    put_back |= watch.note(&app).is_some();
                }
                place_below(&app, front);
                return Ok(app);
            }
        }
        bail!(
            "{} was started but showed no window within {} seconds",
            self.install.target.name,
            LAUNCH_TIMEOUT.as_secs()
        )
    }
}

pub struct WinApps {
    /// Per app, the text field the agent last clicked: where `type_text`
    /// writes, since a background app's own focus does not move.
    typing: Mutex<HashMap<i32, Element>>,
    /// Browser windows whose page was waited for once.
    awake: Mutex<HashSet<usize>>,
}

impl WinApps {
    pub fn new() -> Self {
        WinApps {
            typing: Mutex::new(HashMap::new()),
            awake: Mutex::new(HashSet::new()),
        }
    }

    /// Chromium, and so every Electron app, describes a page only from the
    /// first time someone asks, and takes a moment to. Give it that once.
    fn wake_page(&self, window: HWND, root: &IUIAutomationElement) {
        if !class_name(window).starts_with("Chrome_WidgetWin_")
            || !self.awake.lock().unwrap().insert(window as usize)
        {
            return;
        }
        // It has nothing to describe until it was drawn once.
        let _drawn = drawn(window);
        let started = Instant::now();
        while started.elapsed() < PAGE_WAIT {
            // SAFETY: a search on a live client.
            let page = automation().and_then(|automation| unsafe {
                let document = automation.CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &windows::Win32::System::Variant::VARIANT::from(UIA_DocumentControlTypeId.0),
                )?;
                let page = root.FindFirst(TreeScope_Descendants, &document)?;
                Ok(page.FindFirst(TreeScope_Children, &automation.CreateTrueCondition()?)?)
            });
            if page.is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn window(&self, app: &AppRef) -> anyhow::Result<HWND> {
        main_window(app.pid as u32)
            .with_context(|| format!("{} has no open window", app.target.name))
    }

    /// Where typing and keys go: the field the agent chose, else the field
    /// focused in the app's own thread, else its window.
    fn key_window(&self, app: &AppRef, window: HWND) -> (HWND, Option<Element>) {
        let chosen = self.typing.lock().unwrap().get(&app.pid).cloned();
        if let Some(element) = chosen
            && let Some(field) = element.window()
            && owner_pid(field) == app.pid as u32
        {
            return (field, Some(element));
        }
        let focused = thread_focus(window).filter(|f| owner_pid(*f) == app.pid as u32);
        let element = focused.and_then(|f| {
            // SAFETY: an element lookup on a live client.
            unsafe { automation().ok()?.ElementFromHandle(UiaHwnd(f)) }
                .ok()
                .map(Element)
        });
        (focused.unwrap_or(window), element)
    }

    fn click(
        &self,
        app: &AppRef,
        target: &Element,
        button: MouseButton,
        clicks: u8,
    ) -> anyhow::Result<String> {
        match (button, clicks) {
            (MouseButton::Left, 1) => {
                let role = target.role();
                let own_field = target.window().is_some_and(text_control);
                let drawn_by = main_window(app.pid as u32)
                    .map_or(Delivery::None, |w| windows_input::delivery(&class_name(w)));
                if !own_field
                    && drawn_by == Delivery::Posted
                    && (TEXT_ROLES.contains(&role) || SURFACE_ROLES.contains(&role))
                {
                    // The app draws this itself: a click there puts its own
                    // caret in the field, or lands on that spot of the canvas.
                    return Err(Foreground(format!(
                        "{} has no action of its own",
                        target.describe()
                    ))
                    .into());
                }
                if TEXT_ROLES.contains(&role) {
                    self.typing.lock().unwrap().insert(app.pid, target.clone());
                    return Ok(format!(
                        "Chose {} for type_text. The app's own focus does not move; set_value \
                         also fills a field",
                        target.describe()
                    ));
                }
                if let Some(pressed) = win32_button(target, None).or_else(|| legacy_click(target)) {
                    return pressed;
                }
                let select_first = matches!(
                    target.role(),
                    "listItem" | "treeItem" | "tabItem" | "dataItem" | "radioButton"
                );
                if select_first
                    && let Some(selection) = target
                        .pattern::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                {
                    // SAFETY: a pattern call on a live element.
                    unsafe { selection.Select() }?;
                    return Ok(format!("Selected {}", target.describe()));
                }
                for element in target.lineage(3) {
                    if let Some(invoke) =
                        element.pattern::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    {
                        // SAFETY: as above.
                        return match unsafe { invoke.Invoke() } {
                            Ok(()) => Ok(format!("Pressed {}", element.describe())),
                            // A button that opens a modal dialog returns only
                            // once the dialog closes.
                            Err(error) if timed_out(&error) => Ok(format!(
                                "Pressed {}; the app is still busy, so a dialog may have opened",
                                element.describe()
                            )),
                            Err(error) => Err(error.into()),
                        };
                    }
                    if let Some(toggle) =
                        element.pattern::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    {
                        // SAFETY: as above.
                        unsafe { toggle.Toggle() }?;
                        return Ok(format!("Toggled {}", element.describe()));
                    }
                    if let Some(selection) = element
                        .pattern::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    {
                        // SAFETY: as above.
                        unsafe { selection.Select() }?;
                        return Ok(format!("Selected {}", element.describe()));
                    }
                    if let Some(expand) = element
                        .pattern::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                    {
                        // SAFETY: as above.
                        let state = unsafe { expand.CurrentExpandCollapseState() }?;
                        if state != ExpandCollapseState_LeafNode {
                            if state == ExpandCollapseState_Collapsed {
                                if element.role() == "comboBox" {
                                    focus_page(app)?;
                                }
                                // SAFETY: as above.
                                unsafe { expand.Expand() }?;
                                opened(app, &element, &expand);
                                return Ok(format!("Expanded {}", element.describe()));
                            }
                            // SAFETY: as above.
                            unsafe { expand.Collapse() }?;
                            return Ok(format!("Collapsed {}", element.describe()));
                        }
                    }
                    if element.default_action().is_some() {
                        return self.default_action(&element);
                    }
                }
                Err(Foreground(format!(
                    "{} has no UI Automation action for a click",
                    target.describe()
                ))
                .into())
            }
            (MouseButton::Left, _) => {
                for element in target.lineage(3) {
                    if element.default_action().is_some() {
                        return self.default_action(&element);
                    }
                }
                Err(Foreground(format!(
                    "a double-click on {} has no UI Automation equivalent",
                    target.describe()
                ))
                .into())
            }
            (MouseButton::Right, _) => Err(Foreground(
                "this app has no background route to its context menus".into(),
            )
            .into()),
            (MouseButton::Middle, _) => {
                Err(Foreground("a middle click has no UI Automation equivalent".into()).into())
            }
        }
    }

    /// Refuse to type where a password would go, and where nothing says what
    /// the text would land in.
    fn check_field(&self, app: &AppRef, window: HWND) -> anyhow::Result<()> {
        let chosen = self.typing.lock().unwrap().get(&app.pid).cloned();
        if chosen.as_ref().is_some_and(Element::password) {
            return Err(SecureField.into());
        }
        let automation = automation()?;
        // SAFETY: a search on a live client.
        let focused = unsafe {
            automation
                .CreatePropertyCondition(
                    UIA_HasKeyboardFocusPropertyId,
                    &windows::Win32::System::Variant::VARIANT::from(true),
                )
                .and_then(|condition| {
                    automation
                        .ElementFromHandle(UiaHwnd(window))?
                        .FindFirst(TreeScope_Descendants, &condition)
                })
        }
        .ok()
        .map(Element);
        if focused.as_ref().is_some_and(Element::password) {
            return Err(SecureField.into());
        }
        if chosen.is_none() && focused.is_none() && class_name(window).starts_with("Chrome_") {
            bail!(
                "{} does not say which field would get this. Click the field first",
                app.target.name
            );
        }
        Ok(())
    }

    /// Add `text` to a field that takes it only as a value.
    fn append(&self, app: &AppRef, text: &str) -> anyhow::Result<String> {
        let chosen = self.typing.lock().unwrap().get(&app.pid).cloned();
        let field = chosen.ok_or_else(|| {
            Foreground(format!(
                "click the field of {} to type into first",
                app.target.name
            ))
        })?;
        if field.password() {
            return Err(SecureField.into());
        }
        let value = field
            .pattern::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            // SAFETY: a property read on a live pattern.
            .filter(|p| !unsafe { p.CurrentIsReadOnly() }.is_ok_and(|b| b.as_bool()))
            .ok_or_else(|| {
                Foreground(format!(
                    "{} takes text only from the real keyboard",
                    field.describe()
                ))
            })?;
        // SAFETY: pattern calls on a live element.
        unsafe {
            let before = value
                .CurrentValue()
                .map(|v| v.to_string())
                .unwrap_or_default();
            value.SetValue(&windows::core::BSTR::from(format!("{before}{text}")))?;
        }
        Ok(format!("Added the text to the end of {}", field.describe()))
    }

    fn send_pointer(
        &self,
        app: &AppRef,
        snapshot: &Snapshot,
        input: &Pointer<'_>,
    ) -> anyhow::Result<String> {
        let _dpi = DpiScope::enter();
        let info = WindowInfo::of(snapshot)?;
        match input {
            Pointer::Click {
                at,
                button,
                clicks,
                modifiers,
            } => {
                let (window, point) = info.locate(snapshot, *at)?;
                let under = match at {
                    Place::Element(index) => Some(*index),
                    Place::Point { .. } => info.element_at(point),
                }
                .and_then(|index| match item(&snapshot.elements[index]) {
                    Ok(Item::Ui(element)) => Some(element.clone()),
                    _ => None,
                });
                windows_input::click(window, point, *button, *clicks, modifiers)?;
                let mut typing = self.typing.lock().unwrap();
                match under.filter(|e| TEXT_ROLES.contains(&e.role())) {
                    Some(field) => typing.insert(app.pid, field),
                    None => typing.remove(&app.pid),
                };
                Ok("Sent the click to the window in the background".into())
            }
            Pointer::Drag { from, to } => {
                let (window, start) = info.locate(snapshot, *from)?;
                let (_, end) = info.locate(snapshot, *to)?;
                windows_input::drag(window, start, end)?;
                Ok("Dragged inside the window in the background".into())
            }
            Pointer::Scroll {
                at,
                direction,
                amount,
            } => {
                let (window, point) = info.locate(snapshot, *at)?;
                // About a page: a notch is three lines.
                let notches = (*amount as i32).saturating_mul(5).min(100);
                let (vertical, horizontal) = match direction {
                    ScrollDirection::Up => (notches, 0),
                    ScrollDirection::Down => (-notches, 0),
                    ScrollDirection::Left => (0, -notches),
                    ScrollDirection::Right => (0, notches),
                };
                windows_input::wheel(window, point, vertical, horizontal)?;
                Ok("Turned the wheel over the window in the background".into())
            }
        }
    }

    fn default_action(&self, element: &Element) -> anyhow::Result<String> {
        let legacy: IUIAutomationLegacyIAccessiblePattern = element
            .pattern(UIA_LegacyIAccessiblePatternId)
            .context("no default action")?;
        let action = element.default_action().unwrap_or_default();
        // SAFETY: a pattern call on a live element.
        match unsafe { legacy.DoDefaultAction() } {
            Ok(()) => {}
            Err(error) if timed_out(&error) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(format!("Did \"{action}\" on {}", element.describe()))
    }

    fn choose_menu(&self, menu: &MenuRef) -> anyhow::Result<Performed> {
        if let Some(title) = &menu.top {
            return Ok(Performed {
                how: format!(
                    "Listed the {title} menu's items without opening it on screen; click one to \
                     choose it"
                ),
                expand_menu: Some(title.clone()),
            });
        }
        let Some(command) = menu.command else {
            bail!("{} is a submenu; its items are listed under it", menu.path);
        };
        if !menu.enabled {
            bail!("{} is disabled right now", menu.path);
        }
        post(menu.window as HWND, WM_COMMAND, command as usize, 0)?;
        Ok(Performed {
            how: format!("Chose {}", menu.path),
            expand_menu: None,
        })
    }
}

impl AppDesktop for WinApps {
    fn list(&self) -> anyhow::Result<Vec<AppSummary>> {
        let active = foreground_pid();
        let mut apps: Vec<AppSummary> = windowed_pids()
            .into_iter()
            .map(|(pid, windows)| AppSummary {
                app: AppRef {
                    target: app_for_pid(pid),
                    pid: pid as i32,
                },
                windows,
                active: Some(pid) == active,
                hidden: false,
            })
            .collect();
        apps.sort_by(|a, b| {
            b.active.cmp(&a.active).then_with(|| {
                a.app
                    .target
                    .name
                    .to_lowercase()
                    .cmp(&b.app.target.name.to_lowercase())
            })
        });
        Ok(apps)
    }

    fn open(&self, query: &str, allow: &dyn Fn(&TargetApp) -> bool) -> anyhow::Result<AppRef> {
        if let Some(app) = running(query) {
            return Ok(app);
        }
        let install = find_installed(query)?;
        if !allow(&install.target) {
            // The caller refuses it by name; nothing is launched.
            return Ok(AppRef {
                target: install.target,
                pid: 0,
            });
        }
        let mut launch = Launch::prepare(query, &install);
        launch.child = shell_open(&install.executable)?;
        launch.wait(|_| None)
    }

    fn snapshot(&self, app: &AppRef, expanded: Option<&str>) -> anyhow::Result<Snapshot> {
        let window = self.window(app)?;
        let _dpi = DpiScope::enter();
        let _front = Front::watch(app);
        unminimize(window);
        let automation = automation()?;
        // SAFETY: an element lookup on a live client.
        let root = unsafe { automation.ElementFromHandle(UiaHwnd(window)) }.with_context(|| {
            format!(
                "UI Automation cannot read {} (an app running as administrator is out of \
                     reach)",
                app.target.name
            )
        })?;
        self.wake_page(window, &root);
        let captured = capture_app(window);
        let classic = menu_bar(window);
        let mut walk = Walk {
            nodes: Vec::new(),
            elements: Vec::new(),
            bounds: Vec::new(),
            omitted: 0,
            visible: frame_rect(window),
            deadline: Instant::now() + WALK_BUDGET,
            classic_menu: classic.is_some(),
            per_level: None,
        };
        // The whole window in one call; level by level if that is too much.
        // SAFETY: cache builds on a live element.
        let cached = match unsafe { root.BuildUpdatedCache(&cache_request(TreeScope_Subtree)?) } {
            Ok(cached) => cached,
            Err(_) => {
                let request = cache_request(TreeScope(TreeScope_Element.0 | TreeScope_Children.0))?;
                let cached = unsafe { root.BuildUpdatedCache(&request) }
                    .with_context(|| format!("UI Automation could not read {}", app.target.name))?;
                walk.per_level = Some(request);
                cached
            }
        };
        walk.visit(&cached, 0, false);
        if let Some(bar) = classic {
            for entry in menu_entries(bar) {
                walk.push(
                    Node {
                        depth: 0,
                        role: "menuBarItem".into(),
                        label: entry.title.clone(),
                        enabled: entry.enabled,
                        ..Node::default()
                    },
                    Item::Menu(MenuRef {
                        window: window as usize,
                        command: entry.submenu.is_null().then_some(entry.command),
                        path: entry.title.clone(),
                        top: (!entry.submenu.is_null()).then(|| entry.title.clone()),
                        enabled: entry.enabled,
                    }),
                    None,
                );
                if expanded == Some(entry.title.as_str()) && !entry.submenu.is_null() {
                    walk.menu(window, entry.submenu, std::slice::from_ref(&entry.title), 1);
                }
            }
        }
        let mut layers = vec![Layer {
            hwnd: window as usize,
            rect: frame_rect(window).unwrap_or_default(),
            first: 0,
        }];
        for (popup, rect) in windows_popups::open(window) {
            layers.push(Layer {
                hwnd: popup as usize,
                rect,
                first: walk.nodes.len(),
            });
            walk.popup(popup, rect);
        }
        let (pixels, frame) = match captured {
            Ok((pixels, frame)) => (Ok(pixels), Some(frame)),
            Err(why) => (Err(why), None),
        };
        Ok(Snapshot {
            window_title: window_title(window),
            nodes: walk.nodes,
            elements: walk.elements,
            omitted: walk.omitted,
            pixels,
            window: frame.map(|frame| {
                Arc::new(WindowInfo {
                    hwnd: window as usize,
                    frame,
                    bounds: walk.bounds,
                    layers,
                }) as Handle
            }),
        })
    }

    fn capture(&self, _app: &AppRef, snapshot: &Snapshot) -> Option<Rgba> {
        let info = snapshot.window.as_ref()?.downcast_ref::<WindowInfo>()?;
        capture_app(info.hwnd as HWND)
            .ok()
            .map(|(pixels, _)| pixels)
    }

    fn hit(&self, _app: &AppRef, snapshot: &Snapshot, fx: f64, fy: f64) -> anyhow::Result<Handle> {
        let info = WindowInfo::of(snapshot)?;
        let index = info
            .element_at(info.on_screen(fx, fy))
            .ok_or_else(|| Foreground("no UI Automation element is at that point".into()))?;
        Ok(snapshot.elements[index].clone())
    }

    fn perform(&self, app: &AppRef, step: Step<'_>) -> anyhow::Result<Performed> {
        let front = Front::watch(app);
        let window = main_window(app.pid as u32);
        let inactive = window.map(windows_input::Inactive::keep);
        let drawn = window.and_then(drawn);
        let performed = self.act(app, step);
        done_drawing(drawn);
        drop(inactive);
        let mut performed = performed?;
        if let Some(note) = front.note(app) {
            performed.how.push_str(&note);
        }
        Ok(performed)
    }

    fn pointer(
        &self,
        app: &AppRef,
        snapshot: &Snapshot,
        input: &Pointer<'_>,
    ) -> Option<anyhow::Result<Performed>> {
        let front = Front::watch(app);
        let window = main_window(app.pid as u32);
        let inactive = window.map(windows_input::Inactive::keep);
        let drawn = window.and_then(drawn);
        let sent = self.send_pointer(app, snapshot, input);
        done_drawing(drawn);
        drop(inactive);
        let note = front.note(app).unwrap_or_default();
        Some(sent.map(|how| Performed {
            how: how + &note,
            expand_menu: None,
        }))
    }
}

impl WinApps {
    /// One step, by whichever background route the element offers.
    fn act(&self, app: &AppRef, step: Step<'_>) -> anyhow::Result<Performed> {
        let _dpi = DpiScope::enter();
        let done = |how: String| {
            Ok(Performed {
                how,
                expand_menu: None,
            })
        };
        match step {
            Step::Click {
                element,
                button,
                clicks,
            } => match item(element)? {
                Item::Menu(menu) if button == MouseButton::Left => self.choose_menu(menu),
                Item::Menu(menu) => Err(Foreground(format!(
                    "{} can only be chosen with a left click",
                    menu.path
                ))
                .into()),
                Item::OpenMenu(entry) => {
                    ensure!(entry.enabled, "{} is disabled right now", entry.title);
                    windows_popups::choose(entry.menu as HWND, entry.position)?;
                    done(format!("Chose \"{}\" from the open menu", entry.title))
                }
                Item::Ui(target) => done(self.click(app, target, button, clicks)?),
            },
            Step::Secondary { element, action } => {
                let Item::Ui(target) = item(element)? else {
                    bail!("menu items have no other actions; click one to choose it");
                };
                let wanted = action.trim();
                let wanted_lower = wanted.to_ascii_lowercase();
                if matches!(wanted_lower.as_str(), "toggle" | "invoke" | "press")
                    && let Some(pressed) =
                        win32_button(target, None).or_else(|| legacy_click(target))
                {
                    return done(pressed?);
                }
                let mut offered = Vec::new();
                if let Some(expand) = target
                    .pattern::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                {
                    match wanted_lower.as_str() {
                        // SAFETY: pattern calls on a live element.
                        "expand" => {
                            unsafe { expand.Expand() }?;
                            opened(app, target, &expand);
                            return done(format!("Expanded {}", target.describe()));
                        }
                        "collapse" => {
                            unsafe { expand.Collapse() }?;
                            return done(format!("Collapsed {}", target.describe()));
                        }
                        _ => offered.extend(["expand", "collapse"].map(String::from)),
                    }
                }
                if let Some(toggle) =
                    target.pattern::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                {
                    if wanted_lower == "toggle" {
                        // SAFETY: as above.
                        unsafe { toggle.Toggle() }?;
                        return done(format!("Toggled {}", target.describe()));
                    }
                    offered.push("toggle".into());
                }
                if let Some(selection) =
                    target.pattern::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                {
                    if wanted_lower == "select" {
                        // SAFETY: as above.
                        unsafe { selection.Select() }?;
                        return done(format!("Selected {}", target.describe()));
                    }
                    offered.push("select".into());
                }
                if let Some(invoke) =
                    target.pattern::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                {
                    if matches!(wanted_lower.as_str(), "invoke" | "press") {
                        // SAFETY: as above.
                        match unsafe { invoke.Invoke() } {
                            Ok(()) => {}
                            Err(error) if timed_out(&error) => {}
                            Err(error) => return Err(error.into()),
                        }
                        return done(format!("Pressed {}", target.describe()));
                    }
                    offered.push("invoke".into());
                }
                if let Some(scroll) =
                    target.pattern::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
                {
                    if wanted_lower == "scrollintoview" {
                        // SAFETY: as above.
                        unsafe { scroll.ScrollIntoView() }?;
                        return done(format!("Scrolled {} into view", target.describe()));
                    }
                    offered.push("scrollIntoView".into());
                }
                // Default actions are named in the system's language; they
                // answer to `defaultAction` too.
                if let Some(default) = target.default_action() {
                    if wanted_lower == "defaultaction"
                        || action_name(&default).eq_ignore_ascii_case(wanted)
                        || default.eq_ignore_ascii_case(wanted)
                    {
                        return done(self.default_action(target)?);
                    }
                    offered.push(format!("defaultAction (\"{default}\")"));
                }
                bail!(
                    "{} has no action \"{wanted}\"; it offers: {}",
                    target.describe(),
                    if offered.is_empty() {
                        "none".into()
                    } else {
                        offered.join(", ")
                    }
                )
            }
            Step::SetValue { element, value } => {
                let Item::Ui(target) = item(element)? else {
                    bail!("menu items have no value; click one to choose it");
                };
                if target.password() {
                    return Err(SecureField.into());
                }
                let wanted = value.trim();
                let flag = match wanted.to_ascii_lowercase().as_str() {
                    "true" | "on" | "1" => Some(true),
                    "false" | "off" | "0" => Some(false),
                    _ => None,
                };
                if let Some(on) = flag
                    && let Some(set) = win32_button(target, Some(on))
                {
                    return done(set?);
                }
                if let Some(on) = flag
                    && target.proxied()
                    && let Some(toggle) =
                        target.pattern::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                {
                    // SAFETY: a property read on a live pattern.
                    let state = unsafe { toggle.CurrentToggleState() }?;
                    if (state == ToggleState_On) == on && state != ToggleState_Indeterminate {
                        return done(format!(
                            "{} is already {}",
                            target.describe(),
                            if on { "on" } else { "off" }
                        ));
                    }
                    if let Some(clicked) = legacy_click(target) {
                        return done(clicked?);
                    }
                }
                if let (Some(on), Some(toggle)) = (
                    flag,
                    target.pattern::<IUIAutomationTogglePattern>(UIA_TogglePatternId),
                ) {
                    let wanted_state = if on { ToggleState_On } else { ToggleState_Off };
                    // A three-state checkbox may need two toggles.
                    for _ in 0..3 {
                        // SAFETY: pattern calls on a live element.
                        if unsafe { toggle.CurrentToggleState() }? == wanted_state {
                            return done(format!(
                                "Set {} {}",
                                target.describe(),
                                if on { "on" } else { "off" }
                            ));
                        }
                        unsafe { toggle.Toggle() }?;
                    }
                    bail!("{} did not take the state {wanted}", target.describe());
                }
                if let Some(range) =
                    target.pattern::<IUIAutomationRangeValuePattern>(UIA_RangeValuePatternId)
                    && let Ok(number) = wanted.parse::<f64>()
                {
                    // SAFETY: pattern calls on a live element.
                    let (min, max) = unsafe { (range.CurrentMinimum()?, range.CurrentMaximum()?) };
                    ensure!(
                        (min..=max).contains(&number),
                        "{} takes a number from {min} to {max}",
                        target.describe()
                    );
                    unsafe { range.SetValue(number) }?;
                    return done(format!("Set {} to {number}", target.describe()));
                }
                if let Some(set) = win32_text(target, value) {
                    return done(set?);
                }
                let pattern: IUIAutomationValuePattern = target
                    .pattern(UIA_ValuePatternId)
                    .with_context(|| format!("{} has no value to set", target.describe()))?;
                // SAFETY: pattern calls on a live element.
                if unsafe { pattern.CurrentIsReadOnly() }.is_ok_and(|b| b.as_bool()) {
                    bail!("{} is read-only", target.describe());
                }
                unsafe { pattern.SetValue(&windows::core::BSTR::from(value)) }?;
                done(format!("Set {}", target.describe()))
            }
            Step::Type { text } => {
                let window = self.window(app)?;
                windows_input::wait_for_quiet(window)?;
                refocus(app, window)?;
                let (field, element) = self.key_window(app, window);
                if !text_control(field) {
                    let drawn_by = windows_input::delivery(&class_name(window));
                    if drawn_by != Delivery::Posted {
                        return done(self.append(app, text)?);
                    }
                    self.check_field(app, window)?;
                }
                if element.as_ref().is_some_and(Element::password) {
                    return Err(SecureField.into());
                }
                let Some(element) = element.filter(|e| e.window() == Some(field)) else {
                    return Err(Foreground(format!(
                        "nothing in {} has the keyboard. Click the field to type into first, or \
                         use set_value on it",
                        app.target.name
                    ))
                    .into());
                };
                let mut chars = text.chars().peekable();
                while let Some(c) = chars.next() {
                    match c {
                        '\r' | '\n' => {
                            if c == '\r' && chars.peek() == Some(&'\n') {
                                chars.next();
                            }
                            post_key(field, Key::Named(NamedKey::Enter))?;
                        }
                        '\t' => post_key(field, Key::Named(NamedKey::Tab))?,
                        c => post_char(field, c)?,
                    }
                }
                let chosen = self.typing.lock().unwrap().get(&app.pid).cloned();
                done(format!(
                    "Typed into {}",
                    chosen.as_ref().unwrap_or(&element).describe()
                ))
            }
            Step::Key { chord } => {
                let window = self.window(app)?;
                let held = |m: Modifier| chord.modifiers.contains(&m);
                windows_input::wait_for_quiet(window)?;
                refocus(app, window)?;
                // An open classic menu has the keyboard until it closes.
                if chord.modifiers.is_empty()
                    && let Some((menu, _)) = windows_popups::open(window)
                        .into_iter()
                        .rfind(|(popup, _)| windows_popups::menu_of(*popup).is_some())
                {
                    ensure!(
                        chord.key == Key::Named(NamedKey::Escape),
                        "a menu is open in {}. Click one of its items, or press escape to close \
                         it first",
                        app.target.name
                    );
                    windows_popups::dismiss(menu)?;
                    return done("Closed the open menu".into());
                }
                if let Key::Named(key) = chord.key
                    && LEAVES_FIELD.contains(&key)
                {
                    // A field the app draws itself may lose the caret now.
                    let mut typing = self.typing.lock().unwrap();
                    if typing.get(&app.pid).is_some_and(|f| f.window().is_none()) {
                        typing.remove(&app.pid);
                    }
                }
                if matches!(chord.key, Key::Char(_))
                    && !held(Modifier::Ctrl)
                    && !held(Modifier::Alt)
                    && !text_control(self.key_window(app, window).0)
                {
                    self.check_field(app, window)?;
                }
                if chord.modifiers.is_empty() || chord.modifiers == [Modifier::Shift] {
                    let (target, element) = self.key_window(app, window);
                    let to = element
                        .map(|e| e.describe())
                        .unwrap_or_else(|| app.target.name.clone());
                    match chord.key {
                        Key::Char(c) if chord.modifiers.is_empty() => post_char(target, c)?,
                        Key::Char(c) if c.is_alphabetic() => {
                            for upper in c.to_uppercase() {
                                post_char(target, upper)?;
                            }
                        }
                        Key::Named(_) if chord.modifiers.is_empty() => post_key(target, chord.key)?,
                        Key::Modifier(_) => bail!("press_key needs a key, not only a modifier"),
                        _ => windows_input::chord(target, &chord.modifiers, chord.key)?,
                    }
                    return done(format!("Sent {} to {to}", chord.label));
                }
                if chord.modifiers == [Modifier::Alt] && chord.key == Key::Named(NamedKey::F(4)) {
                    post(window, WM_CLOSE, 0, 0)?;
                    return done(format!(
                        "Asked {} to close its window (alt+f4)",
                        app.target.name
                    ));
                }
                if (held(Modifier::Ctrl) || held(Modifier::Alt))
                    && let Some((entry, path)) = menu_item_for(window, chord)
                {
                    if !entry.enabled {
                        bail!("{path} ({}) is disabled right now", chord.label);
                    }
                    post(window, WM_COMMAND, entry.command as usize, 0)?;
                    return done(format!("Chose {path}, the menu item for {}", chord.label));
                }
                ensure!(
                    !held(Modifier::Win),
                    "{} belongs to Windows, not to {}. Nothing was sent",
                    chord.label,
                    app.target.name
                );
                if windows_input::delivery(&class_name(window)) == Delivery::None {
                    return Err(Foreground(format!(
                        "{} takes {} only from the real keyboard, and no menu item of its shows \
                         it. Look for the command in its menus or buttons",
                        app.target.name, chord.label
                    ))
                    .into());
                }
                let (target, _) = self.key_window(app, window);
                windows_input::chord(target, &chord.modifiers, chord.key)?;
                done(format!("Pressed {} in {}", chord.label, app.target.name))
            }
            Step::Scroll {
                element,
                direction,
                amount,
            } => {
                let Item::Ui(target) = item(element)? else {
                    bail!("menus listed here do not scroll");
                };
                let vertical = matches!(direction, ScrollDirection::Up | ScrollDirection::Down);
                let scroller = target.lineage(10).find_map(|e| {
                    let pattern: IUIAutomationScrollPattern = e.pattern(UIA_ScrollPatternId)?;
                    // SAFETY: property reads on a live pattern.
                    let scrollable = unsafe {
                        if vertical {
                            pattern.CurrentVerticallyScrollable()
                        } else {
                            pattern.CurrentHorizontallyScrollable()
                        }
                    }
                    .is_ok_and(|b| b.as_bool());
                    scrollable.then_some(pattern)
                });
                let scroller = scroller.ok_or_else(|| {
                    Foreground(format!(
                        "{} is not inside an area that scrolls {}",
                        target.describe(),
                        if vertical { "vertically" } else { "sideways" }
                    ))
                })?;
                let percent = || {
                    // SAFETY: property reads on a live pattern.
                    unsafe {
                        if vertical {
                            scroller.CurrentVerticalScrollPercent()
                        } else {
                            scroller.CurrentHorizontalScrollPercent()
                        }
                    }
                    .unwrap_or(0.0)
                };
                let before = percent();
                let step = match direction {
                    ScrollDirection::Up | ScrollDirection::Left => ScrollAmount_LargeDecrement,
                    ScrollDirection::Down | ScrollDirection::Right => ScrollAmount_LargeIncrement,
                };
                for _ in 0..amount {
                    // SAFETY: a pattern call on a live element.
                    let scrolled = unsafe {
                        if vertical {
                            scroller.Scroll(ScrollAmount_NoAmount, step)
                        } else {
                            scroller.Scroll(step, ScrollAmount_NoAmount)
                        }
                    };
                    // The far end refuses another page.
                    if scrolled.is_err() {
                        break;
                    }
                }
                done(format!(
                    "Scrolled {} from {before:.0}% to {:.0}%",
                    format!("{direction:?}").to_lowercase(),
                    percent()
                ))
            }
        }
    }
}

#[cfg(test)]
#[path = "windows_live.rs"]
mod live;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_text_splits_into_title_and_shortcut() {
        assert_eq!(
            split_menu_text("&Save\tCtrl+S"),
            ("Save".into(), Some("Ctrl+S".into()))
        );
        assert_eq!(
            split_menu_text("Save && E&xit"),
            ("Save & Exit".into(), None)
        );
        assert_eq!(split_menu_text("&Open...\t"), ("Open...".into(), None));
    }

    #[test]
    fn shown_shortcuts_match_chords_in_any_order_and_language() {
        let chord = |s: &str| Chord::parse(s).unwrap();
        assert!(shortcut_matches("Ctrl+S", &chord("ctrl+s")));
        assert!(shortcut_matches("Strg+Umschalt+S", &chord("shift+ctrl+s")));
        assert!(shortcut_matches("F5", &chord("f5")));
        assert!(shortcut_matches("Ctrl+Del", &chord("ctrl+delete")));
        assert!(!shortcut_matches("Ctrl+Shift+S", &chord("ctrl+s")));
        assert!(!shortcut_matches("Ctrl+O", &chord("ctrl+s")));
    }

    #[test]
    fn roles_and_actions_read_short() {
        assert_eq!(role(UIA_ButtonControlTypeId), "button");
        assert_eq!(role(UIA_EditControlTypeId), "edit");
        assert_eq!(role(UIA_AppBarControlTypeId), "appBar");
        assert_eq!(role(UIA_CONTROLTYPE_ID(1)), "");
        assert_eq!(action_name("Double Click"), "doubleClick");
        assert_eq!(action_name("Open"), "open");
    }

    #[test]
    fn only_apps_are_started_never_paths_or_script_hosts() {
        for query in [
            r"C:\Windows\System32\notepad.exe",
            r"C:\Users\someone\run.ps1",
            r"..\notepad",
            "C:notepad.exe",
            "tools/notepad",
            "",
        ] {
            assert!(installed(query).is_none(), "{query}");
        }
        for host in [
            "wscript",
            "cscript.exe",
            "mshta",
            "rundll32",
            "regsvr32",
            "msiexec",
        ] {
            assert!(installed(host).is_none(), "{host}");
        }
        let notepad = installed("notepad").expect("Notepad is a system program");
        assert!(launchable(&notepad.executable));
        assert_eq!(
            notepad
                .target
                .id
                .map(|id| id.to_ascii_lowercase())
                .as_deref(),
            Some("notepad.exe")
        );
    }

    #[test]
    fn queries_match_names_and_executables() {
        let notepad = TargetApp {
            name: "Notepad".into(),
            id: Some("Notepad.exe".into()),
            own: false,
        };
        for query in ["notepad", "Notepad.exe", "NOTEPAD", " notepad "] {
            assert!(matches(&notepad, query), "{query}");
        }
        assert!(!matches(&notepad, "note"));
    }

    mod fixture {
        //! A classic window of this process to drive: a menu bar (File ›
        //! Save, Ctrl+S; Edit › Clear), a text box, a Clear button and a
        //! checkbox. Shown without activation, so it never takes the user's
        //! focus, and no real app is touched.

        use std::sync::atomic::{AtomicUsize, Ordering};

        use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreateMenu, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
            DispatchMessageW, GetMessageW, MSG, PostQuitMessage, RegisterClassW, SetMenu,
            SetWindowTextW, ShowWindow, TranslateMessage, WM_DESTROY, WNDCLASSW,
        };

        use super::*;

        pub const TITLE: &str = "Halterio Computer Use fixture";
        const SAVE: usize = 101;
        const CLEAR: usize = 201;
        const CLEAR_BUTTON: usize = 2;
        static EDIT: AtomicUsize = AtomicUsize::new(0);

        unsafe extern "system" fn procedure(
            window: HWND,
            message: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            // SAFETY: plain window calls from the window's own thread.
            unsafe {
                match message {
                    WM_COMMAND => match wparam & 0xFFFF {
                        SAVE => {
                            SetWindowTextW(window, wide("saved").as_ptr());
                        }
                        CLEAR | CLEAR_BUTTON => {
                            SetWindowTextW(EDIT.load(Ordering::SeqCst) as HWND, wide("").as_ptr());
                        }
                        _ => {}
                    },
                    WM_DESTROY => PostQuitMessage(0),
                    _ => {}
                }
                DefWindowProcW(window, message, wparam, lparam)
            }
        }

        /// The window, and its thread, which exits once it is closed.
        pub fn open() -> (HWND, std::thread::JoinHandle<()>) {
            let (opened, window) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                // SAFETY: a window, its menus and children created and pumped
                // on this thread; strings outlive each call.
                unsafe {
                    let class = wide("HalterioComputerUseFixture");
                    RegisterClassW(&WNDCLASSW {
                        lpfnWndProc: Some(procedure),
                        lpszClassName: class.as_ptr(),
                        ..Default::default()
                    });
                    let child =
                        |class: &str, text: &str, style: u32, rect: [i32; 4], id: usize, parent| {
                            CreateWindowExW(
                                0,
                                wide(class).as_ptr(),
                                wide(text).as_ptr(),
                                0x5000_0000 | style, // WS_CHILD | WS_VISIBLE
                                rect[0],
                                rect[1],
                                rect[2],
                                rect[3],
                                parent,
                                id as HMENU,
                                null_mut(),
                                null_mut(),
                            )
                        };
                    let window = CreateWindowExW(
                        0,
                        class.as_ptr(),
                        wide(TITLE).as_ptr(),
                        0x00CF_0000, // WS_OVERLAPPEDWINDOW
                        80,
                        80,
                        560,
                        380,
                        null_mut(),
                        null_mut(),
                        null_mut(),
                        null_mut(),
                    );
                    let bar = CreateMenu();
                    let file = CreatePopupMenu();
                    AppendMenuW(file, 0, SAVE, wide("&Save\tCtrl+S").as_ptr());
                    AppendMenuW(bar, 0x10, file as usize, wide("&File").as_ptr()); // MF_POPUP
                    let edit_menu = CreatePopupMenu();
                    AppendMenuW(edit_menu, 0, CLEAR, wide("&Clear").as_ptr());
                    AppendMenuW(bar, 0x10, edit_menu as usize, wide("&Edit").as_ptr());
                    SetMenu(window, bar);
                    // ES_MULTILINE | ES_AUTOVSCROLL, with WS_BORDER | WS_VSCROLL.
                    let edit = child(
                        "EDIT",
                        "",
                        0x0080_0000 | 0x0020_0000 | 0x44,
                        [12, 12, 360, 200],
                        1,
                        window,
                    );
                    EDIT.store(edit as usize, Ordering::SeqCst);
                    child(
                        "BUTTON",
                        "Clear",
                        0,
                        [390, 12, 120, 32],
                        CLEAR_BUTTON,
                        window,
                    );
                    child("BUTTON", "Wrap", 0x3, [390, 56, 120, 32], 3, window); // BS_AUTOCHECKBOX
                    ShowWindow(window, SW_SHOWNOACTIVATE);
                    opened.send(window as usize).unwrap();
                    let mut message = MSG::default();
                    while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            });
            (window.recv().unwrap() as HWND, thread)
        }
    }

    /// Drives a window of this test process in the background: the tree,
    /// the image and hit-testing, typing, a checkbox, a shortcut through the
    /// menu, and a menu listed without opening it:
    /// `cargo test -p halterio-engine --lib computer_use::windows_apps -- --ignored --nocapture`
    #[test]
    #[ignore = "opens a window on the desktop"]
    fn live_fixture_window() {
        let (window, thread) = fixture::open();
        let apps = WinApps::new();
        let app = AppRef {
            target: app_for_pid(std::process::id()),
            pid: std::process::id() as i32,
        };
        let settle = || std::thread::sleep(Duration::from_millis(250));
        let look = |expanded: Option<&str>| {
            // SAFETY: a plain window query.
            let front = unsafe { GetForegroundWindow() };
            assert_ne!(front, window, "the fixture came to the front");
            let snapshot = apps.snapshot(&app, expanded).unwrap();
            println!(
                "{}",
                super::super::apps::render_tree(&snapshot.nodes, snapshot.omitted)
            );
            snapshot
        };
        let find = |snapshot: &Snapshot, role: &str, label: &str| {
            snapshot
                .nodes
                .iter()
                .position(|n| n.role == role && n.label.starts_with(label))
                .unwrap_or_else(|| panic!("no {role} \"{label}\""))
        };
        let click = |snapshot: &Snapshot, index: usize| {
            let done = apps
                .perform(
                    &app,
                    Step::Click {
                        element: &snapshot.elements[index],
                        button: MouseButton::Left,
                        clicks: 1,
                    },
                )
                .unwrap();
            println!("{}", done.how);
            done
        };

        // It paints itself first.
        settle();
        let seen = look(None);
        assert_eq!(seen.window_title.as_deref(), Some(fixture::TITLE));
        let pixels = seen.pixels.as_ref().expect("a window image");
        println!("image: {}x{}", pixels.width, pixels.height);
        let png = super::super::pixels::encode_png(pixels).unwrap();
        std::fs::write(std::env::temp_dir().join("halterio-fixture.png"), png).unwrap();
        // The window fills the image, scaled or not: no black margin.
        let corner = ((pixels.height - 8) * pixels.width + pixels.width - 8) as usize * 4;
        assert_ne!(
            &pixels.data[corner..corner + 3],
            &[0, 0, 0],
            "a black margin"
        );
        // A point of the image lands on the element drawn there.
        let info = seen
            .window
            .as_ref()
            .unwrap()
            .downcast_ref::<WindowInfo>()
            .unwrap();
        let button = find(&seen, "button", "Clear");
        let bounds = info.bounds[button].expect("the button's bounds");
        let (width, height) = (
            (info.frame.right - info.frame.left) as f64,
            (info.frame.bottom - info.frame.top) as f64,
        );
        let fx = ((bounds.left + bounds.right) as f64 / 2.0 - info.frame.left as f64) / width;
        let fy = ((bounds.top + bounds.bottom) as f64 / 2.0 - info.frame.top as f64) / height;
        let hit = apps.hit(&app, &seen, fx, fy).unwrap();
        assert!(
            Arc::ptr_eq(&hit, &seen.elements[button]),
            "the hit is the button"
        );

        click(&seen, find(&seen, "document", ""));
        apps.perform(
            &app,
            Step::Type {
                text: "hello\nworld",
            },
        )
        .unwrap();
        settle();
        let seen = look(None);
        let edit = find(&seen, "document", "");
        assert_eq!(seen.nodes[edit].value.as_deref(), Some("hello\nworld"));

        click(&seen, find(&seen, "checkBox", "Wrap"));
        settle();
        let seen = look(None);
        assert_eq!(
            seen.nodes[find(&seen, "checkBox", "Wrap")].value.as_deref(),
            Some("on")
        );

        let saved = apps
            .perform(
                &app,
                Step::Key {
                    chord: &Chord::parse("ctrl+s").unwrap(),
                },
            )
            .unwrap();
        assert!(saved.how.contains("File › Save"), "{}", saved.how);
        settle();
        let seen = look(None);
        assert_eq!(seen.window_title.as_deref(), Some("saved"));

        let opened = click(&seen, find(&seen, "menuBarItem", "Edit"));
        assert_eq!(opened.expand_menu.as_deref(), Some("Edit"));
        let seen = look(Some("Edit"));
        click(&seen, find(&seen, "menuItem", "Clear"));
        settle();
        let seen = look(Some("Edit"));
        let edit = find(&seen, "document", "");
        assert_eq!(seen.nodes[edit].value, None, "cleared");

        apps.perform(
            &app,
            Step::SetValue {
                element: &seen.elements[edit],
                value: "set directly",
            },
        )
        .unwrap();
        let seen = look(None);
        assert_eq!(
            seen.nodes[find(&seen, "document", "")].value.as_deref(),
            Some("set directly")
        );

        post(window, WM_CLOSE, 0, 0).unwrap();
        thread.join().unwrap();
    }

    /// A Windows Forms window in another process, shown without activation.
    const FORMS_FIXTURE: &str = r#"
Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing -TypeDefinition @'
using System.Drawing;
using System.Windows.Forms;
public class Fixture : Form {
    protected override bool ShowWithoutActivation { get { return true; } }
    public Fixture() {
        Text = "Halterio Computer Use fixture (Forms)";
        StartPosition = FormStartPosition.Manual;
        Location = new Point(140, 140);
        Size = new Size(480, 260);
        var name = new TextBox { Location = new Point(16, 16), Width = 220 };
        var greet = new Button { Text = "Greet", Location = new Point(256, 14), Width = 100 };
        greet.Click += (s, e) => Text = "Hello " + name.Text;
        var loud = new CheckBox { Text = "Loud", Location = new Point(16, 56) };
        Controls.AddRange(new Control[] { name, greet, loud });
    }
}
'@
[System.Windows.Forms.Application]::Run((New-Object Fixture))
"#;

    /// Drives a Windows Forms window of another process: set_value, a
    /// button, a checkbox and typing, all without it coming to the front:
    /// `cargo test -p halterio-engine --lib computer_use::windows_apps -- --ignored --nocapture`
    #[test]
    #[ignore = "opens a window on the desktop"]
    fn live_other_process() {
        use std::os::windows::process::CommandExt;
        const TITLE: &str = "Halterio Computer Use fixture (Forms)";
        let mut child = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", FORMS_FIXTURE])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .unwrap();
        let started = Instant::now();
        let window = loop {
            if let Some(found) = app_windows()
                .into_iter()
                .find(|w| window_title(w.hwnd).as_deref() == Some(TITLE))
            {
                break found;
            }
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the form never opened"
            );
            std::thread::sleep(Duration::from_millis(200));
        };
        let apps = WinApps::new();
        let app = AppRef {
            target: app_for_pid(window.pid),
            pid: window.pid as i32,
        };
        let look = || {
            std::thread::sleep(Duration::from_millis(300));
            // SAFETY: a plain window query.
            assert_ne!(
                unsafe { GetForegroundWindow() },
                window.hwnd,
                "the form came to the front"
            );
            let snapshot = apps.snapshot(&app, None).unwrap();
            println!(
                "{}",
                super::super::apps::render_tree(&snapshot.nodes, snapshot.omitted)
            );
            snapshot
        };
        let find = |snapshot: &Snapshot, role: &str, label: &str| {
            snapshot
                .nodes
                .iter()
                .position(|n| n.role == role && n.label.starts_with(label))
                .unwrap_or_else(|| panic!("no {role} \"{label}\""))
        };
        let act = |step: Step<'_>| println!("{}", apps.perform(&app, step).unwrap().how);
        let click = |snapshot: &Snapshot, index: usize| {
            act(Step::Click {
                element: &snapshot.elements[index],
                button: MouseButton::Left,
                clicks: 1,
            })
        };

        let seen = look();
        assert!(seen.pixels.is_ok(), "{:?}", seen.pixels.as_ref().err());
        let name = find(&seen, "edit", "");
        act(Step::SetValue {
            element: &seen.elements[name],
            value: "Ada",
        });
        click(&seen, find(&seen, "button", "Greet"));
        let seen = look();
        assert_eq!(seen.window_title.as_deref(), Some("Hello Ada"));

        click(&seen, find(&seen, "checkBox", "Loud"));
        let seen = look();
        assert_eq!(
            seen.nodes[find(&seen, "checkBox", "Loud")].value.as_deref(),
            Some("on")
        );

        click(&seen, find(&seen, "edit", ""));
        act(Step::Type { text: " Lovelace" });
        let seen = look();
        assert_eq!(
            seen.nodes[find(&seen, "edit", "")].value.as_deref(),
            Some("Ada Lovelace")
        );

        post(window.hwnd, WM_CLOSE, 0, 0).unwrap();
        if child.wait_timeout_or_kill() {
            println!("the form closed");
        }
    }

    /// Starts Calculator (a Store app, XAML) in the background, presses
    /// buttons and reads the result, then closes it. Skipped when Calculator
    /// is already open, so nobody's calculation is touched:
    /// `cargo test -p halterio-engine --lib computer_use::windows_apps -- --ignored --nocapture`
    #[test]
    #[ignore = "starts Calculator"]
    fn live_calculator() {
        let apps = WinApps::new();
        if apps
            .list()
            .unwrap()
            .iter()
            .any(|a| a.app.target.id.as_deref() == Some("CalculatorApp.exe"))
        {
            println!("Calculator is already open; skipped");
            return;
        }
        // SAFETY: a plain window query.
        let front = unsafe { GetForegroundWindow() };
        let app = apps.open("calc", &|_| true).unwrap();
        println!("{app:?}");
        std::thread::sleep(Duration::from_secs(1));
        let seen = apps.snapshot(&app, None).unwrap();
        println!(
            "{}",
            super::super::apps::render_tree(&seen.nodes, seen.omitted)
        );
        /// Closes what the test opened, however it ends.
        struct Close(HWND);
        impl Drop for Close {
            fn drop(&mut self) {
                let _ = post(self.0, WM_CLOSE, 0, 0);
            }
        }
        let window = main_window(app.pid as u32).unwrap();
        let _close = Close(window);
        // SAFETY: as above.
        let came_forward = unsafe { GetForegroundWindow() } == window && front != window;
        assert!(!came_forward, "came to the front on launch");
        let order: Vec<HWND> = app_windows().into_iter().map(|w| w.hwnd).collect();
        let at = |w: HWND| order.iter().position(|o| *o == w);
        println!("z-order: user {:?}, Calculator {:?}", at(front), at(window));
        if let (Some(user), Some(ours)) = (at(front), at(window)) {
            assert!(user < ours, "opened on top of the user's window");
        }
        let pixels = seen.pixels.as_ref().expect("a window image");
        let png = super::super::pixels::encode_png(pixels).unwrap();
        std::fs::write(std::env::temp_dir().join("halterio-calculator.png"), png).unwrap();
        // The digit buttons are named in words.
        let digit = |snapshot: &Snapshot, d: &str| {
            snapshot
                .nodes
                .iter()
                .position(|n| n.role == "button" && n.label == d)
                .unwrap_or_else(|| panic!("no button {d}"))
        };
        for d in ["Seven", "Eight"] {
            let done = apps
                .perform(
                    &app,
                    Step::Click {
                        element: &seen.elements[digit(&seen, d)],
                        button: MouseButton::Left,
                        clicks: 1,
                    },
                )
                .unwrap();
            println!("{}", done.how);
        }
        std::thread::sleep(Duration::from_millis(400));
        let after = apps.snapshot(&app, None).unwrap();
        let shown = super::super::apps::render_tree(&after.nodes, after.omitted);
        // SAFETY: as above.
        let came_forward = unsafe { GetForegroundWindow() } == window && front != window;
        assert!(!came_forward, "came to the front after clicks");
        assert!(shown.contains("78"), "{shown}");
    }

    trait WaitOrKill {
        /// Wait a few seconds for the process to exit, then kill it.
        fn wait_timeout_or_kill(&mut self) -> bool;
    }

    impl WaitOrKill for std::process::Child {
        fn wait_timeout_or_kill(&mut self) -> bool {
            for _ in 0..50 {
                if self.try_wait().ok().flatten().is_some() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = self.kill();
            false
        }
    }
}
