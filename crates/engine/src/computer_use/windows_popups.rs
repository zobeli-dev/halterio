//! An app's open popups: context menus, dropdown lists, autocompletion. They
//! are windows of their own, so without this an agent that opens a context
//! menu in the background would never see it.

use windows::Win32::Foundation::RECT;
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, GetWindowThreadProcessId, HMENU,
    IsWindowVisible, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use super::Rgba;
use super::windows_apps::{class_name, cloaked, post, send, window_rect};

/// A classic menu that is open on screen.
pub(super) const MENU_CLASS: &str = "#32768";
const MN_GETHMENU: u32 = 0x01E1;
const MN_CANCELMENUS: u32 = 0x01E6;
const MN_BUTTONDOWN: u32 = 0x01ED;
const MN_BUTTONUP: u32 = 0x01EF;
/// The most popups one state lists; a menu with its submenus stays below it.
const MAX_POPUPS: usize = 5;
/// Smaller ones are shadows, carets and grips.
const MIN_SIDE: i32 = 16;
/// Popups with nothing to act on.
const PASSIVE: &[&str] = &[
    "tooltips_class32",
    "SysShadow",
    "IME",
    "MSCTFIME UI",
    "CLIPBRDWNDCLASS",
];

fn is_popup(window: HWND) -> bool {
    let class = class_name(window);
    if class == MENU_CLASS {
        return true;
    }
    // SAFETY: plain style queries.
    let (style, extended) = unsafe {
        (
            GetWindowLongPtrW(window, GWL_STYLE) as u32,
            GetWindowLongPtrW(window, GWL_EXSTYLE) as u32,
        )
    };
    // Menus that apps draw themselves have no style in common but this.
    style & WS_POPUP != 0
        && style & WS_CAPTION != WS_CAPTION
        && extended & (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST) != 0
        && extended & WS_EX_TRANSPARENT == 0
        && !PASSIVE.contains(&class.as_str())
}

/// The popups `main`'s process shows in front of it, back to front.
pub(super) fn open(main: HWND) -> Vec<(HWND, RECT)> {
    unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> i32 {
        // SAFETY: `list` is the Vec below, alive for the enumeration.
        unsafe { (*(list as *mut Vec<HWND>)).push(window) };
        1
    }
    let process = |window: HWND| {
        let mut pid = 0u32;
        // SAFETY: writes the owning process id.
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        pid
    };
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback only pushes onto `all`, which outlives the call.
    unsafe { EnumWindows(Some(collect), &mut all as *mut Vec<HWND> as LPARAM) };
    let owner = process(main);
    let mut found: Vec<(HWND, RECT)> = all
        .into_iter()
        .take_while(|window| *window != main)
        // SAFETY: a plain window query.
        .filter(|window| unsafe { IsWindowVisible(*window) } != 0)
        .filter(|window| process(*window) == owner && is_popup(*window) && !cloaked(*window))
        .filter_map(|window| Some((window, window_rect(window)?)))
        .filter(|(_, r)| r.right - r.left >= MIN_SIDE && r.bottom - r.top >= MIN_SIDE)
        .take(MAX_POPUPS)
        .collect();
    found.reverse();
    found
}

/// The menu an open classic menu window shows.
pub(super) fn menu_of(window: HWND) -> Option<HMENU> {
    if class_name(window) != MENU_CLASS {
        return None;
    }
    let menu = send(window, MN_GETHMENU, 0, 0).ok()? as HMENU;
    (!menu.is_null()).then_some(menu)
}

/// Choose the item at `position` of an open classic menu, or open its
/// submenu. A menu behind other windows ignores keys, so these are the
/// messages it sends itself for a click on an item.
pub(super) fn choose(window: HWND, position: u32) -> anyhow::Result<()> {
    post(window, MN_BUTTONDOWN, position as usize, 0)?;
    post(window, MN_BUTTONUP, position as usize, 0)
}

/// Close an open classic menu, with its submenus.
pub(super) fn dismiss(window: HWND) -> anyhow::Result<()> {
    post(window, MN_CANCELMENUS, 0, 0)
}

/// Draw `popup` (at `rect` on screen) onto the image of a window at `frame`,
/// where they overlap. Both are at screen scale.
pub(super) fn overlay(image: &mut Rgba, frame: &RECT, popup: &Rgba, rect: &RECT) {
    let left = rect.left.max(frame.left);
    let right = (rect.left + popup.width as i32).min(frame.left + image.width as i32);
    let top = rect.top.max(frame.top);
    let bottom = (rect.top + popup.height as i32).min(frame.top + image.height as i32);
    if left >= right {
        return;
    }
    let bytes = (right - left) as usize * 4;
    for y in top..bottom {
        let from =
            ((y - rect.top) as usize * popup.width as usize + (left - rect.left) as usize) * 4;
        let to =
            ((y - frame.top) as usize * image.width as usize + (left - frame.left) as usize) * 4;
        image.data[to..to + bytes].copy_from_slice(&popup.data[from..from + bytes]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_popup_is_drawn_where_it_overlaps_the_window() {
        let solid = |w: u32, h: u32, v: u8| Rgba::new(w, h, vec![v; (w * h * 4) as usize]).unwrap();
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let mut image = solid(4, 4, 1);
        // Hangs over the right and top edges.
        overlay(
            &mut image,
            &rect(10, 10, 14, 14),
            &solid(3, 3, 9),
            &rect(13, 9, 16, 12),
        );
        let at = |x: usize, y: usize| image.data[(y * 4 + x) * 4];
        assert_eq!((at(3, 0), at(3, 1)), (9, 9));
        assert_eq!((at(2, 0), at(3, 2), at(0, 0)), (1, 1, 1));
        // Beside the window: nothing to draw.
        let before = image.clone();
        overlay(
            &mut image,
            &rect(10, 10, 14, 14),
            &solid(3, 3, 9),
            &rect(20, 10, 23, 13),
        );
        assert_eq!(image, before);
    }
}
