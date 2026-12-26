//! Shell icon for a Windows file whose own resources have no picture.
//!
//! App execution aliases (`wt.exe` in WindowsApps) are zero-byte reparse
//! points. The shell still knows the package icon; a PE parser does not.

use std::ffi::c_void;
use std::path::Path;

use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx};
use windows::core::PCWSTR;

const SIDE: u32 = 32;

pub(super) fn shell_png(path: &Path) -> Option<Vec<u8>> {
    let wide: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str())
        .chain(std::iter::once(0))
        .collect();
    let rgba = unsafe { icon_rgba(PCWSTR(wide.as_ptr()))? };
    super::pe::encode_rgba(SIDE, SIDE, &rgba)
}

unsafe fn icon_rgba(path: PCWSTR) -> Option<Vec<u8>> {
    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let found = unsafe {
        SHGetFileInfoW(
            path,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(std::ptr::addr_of_mut!(info)),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if found == 0 || info.hIcon.is_invalid() {
        return None;
    }
    let rgba = unsafe { draw_icon(info.hIcon) };
    let _ = unsafe { DestroyIcon(info.hIcon) };
    rgba
}

unsafe fn draw_icon(icon: windows::Win32::UI::WindowsAndMessaging::HICON) -> Option<Vec<u8>> {
    let screen = unsafe { GetDC(None) };
    if screen.is_invalid() {
        return None;
    }
    let mem = unsafe { CreateCompatibleDC(Some(screen)) };
    if mem.is_invalid() {
        unsafe { ReleaseDC(None, screen) };
        return None;
    }
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIDE as i32,
            biHeight: -(SIDE as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels: *mut c_void = std::ptr::null_mut();
    let dib = unsafe { CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut pixels, None, 0) };
    let Ok(dib) = dib else {
        let _ = unsafe { DeleteDC(mem) };
        unsafe { ReleaseDC(None, screen) };
        return None;
    };
    if pixels.is_null() {
        let _ = unsafe { DeleteObject(HGDIOBJ(dib.0)) };
        let _ = unsafe { DeleteDC(mem) };
        unsafe { ReleaseDC(None, screen) };
        return None;
    }
    let _previous = unsafe { SelectObject(mem, HGDIOBJ(dib.0)) };
    let drew = unsafe {
        DrawIconEx(
            mem,
            0,
            0,
            icon,
            SIDE as i32,
            SIDE as i32,
            0,
            None,
            DI_NORMAL,
        )
    };
    let rgba = drew.ok().map(|_| {
        let len = (SIDE * SIDE * 4) as usize;
        let bgra = unsafe { std::slice::from_raw_parts(pixels as *const u8, len) };
        let mut rgba = Vec::with_capacity(len);
        let mut colored = false;
        for chunk in bgra.chunks_exact(4) {
            colored |= chunk[0] | chunk[1] | chunk[2] != 0;
            rgba.push(chunk[2]);
            rgba.push(chunk[1]);
            rgba.push(chunk[0]);
            rgba.push(chunk[3]);
        }
        if colored && rgba.chunks_exact(4).all(|pixel| pixel[3] == 0) {
            for pixel in rgba.chunks_exact_mut(4) {
                if pixel[0] | pixel[1] | pixel[2] != 0 {
                    pixel[3] = 255;
                }
            }
        }
        rgba
    });
    let _ = unsafe { DeleteObject(HGDIOBJ(dib.0)) };
    let _ = unsafe { DeleteDC(mem) };
    unsafe { ReleaseDC(None, screen) };
    rgba
}
