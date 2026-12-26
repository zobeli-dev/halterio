//! The app icon as a status surface: a badge with how many sessions need
//! the user, and a single bounce when one starts waiting while the app is in
//! the background. The badge: macOS's `NSDockTile`, a taskbar overlay icon
//! on Windows (a plain dot, with the count only in its description), and on
//! Linux the `com.canonical.Unity.LauncherEntry` count on desktops whose
//! launcher draws it ([`badge_supported`]). The bounce is macOS only
//! (`requestUserAttention:`).
//!
//! App process only: macOS goes through `NSApplication`, which the engine
//! binary never loads.

/// Show `count` on the app icon; 0 clears it. Any thread.
pub fn set_badge(count: usize) {
    #[cfg(target_os = "macos")]
    super::on_main(move || unsafe { macos::set_badge(count) });
    #[cfg(target_os = "linux")]
    super::linux::set_badge(count);
    #[cfg(windows)]
    super::windows::set_badge(count);
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let _ = count;
}

/// Whether [`set_badge`] shows anywhere here, so Settings offers the switch
/// only where it does something. On Linux the answer comes from a background
/// check that the first [`set_badge`] starts; it reads false until then.
pub fn badge_supported() -> bool {
    #[cfg(any(target_os = "macos", windows))]
    return true;
    #[cfg(target_os = "linux")]
    return super::linux::badge_supported();
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    return false;
}

/// Bounce the Dock icon once (an informational request, which stops by
/// itself). Ignored by the system while the app is active. Any thread.
pub fn request_attention() {
    #[cfg(target_os = "macos")]
    super::on_main(|| unsafe { macos::request_attention() });
}

/// The badge text for `count`: none at 0, the number up to 99, then "99+"
/// so the label stays small. macOS's Dock label; Windows shows a dot instead.
pub fn badge_label(count: usize) -> Option<String> {
    match count {
        0 => None,
        1..=99 => Some(count.to_string()),
        _ => Some("99+".to_owned()),
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::CString;

    use objc::runtime::{Class, Object};
    use objc::{class, msg_send, sel, sel_impl};

    /// `NSInformationalRequest`: one bounce rather than bouncing until the
    /// app is activated (`NSCriticalRequest`).
    const NS_INFORMATIONAL_REQUEST: u64 = 10;

    /// The shared application, or null outside an AppKit process.
    unsafe fn app() -> *mut Object {
        let Some(class) = Class::get("NSApplication") else {
            return std::ptr::null_mut();
        };
        unsafe { msg_send![class, sharedApplication] }
    }

    /// Main thread.
    pub(super) unsafe fn set_badge(count: usize) {
        unsafe {
            let app = app();
            if app.is_null() {
                return;
            }
            let tile: *mut Object = msg_send![app, dockTile];
            if tile.is_null() {
                return;
            }
            let label: *mut Object = match super::badge_label(count)
                .and_then(|label| CString::new(label).ok())
            {
                Some(label) => msg_send![class!(NSString), stringWithUTF8String: label.as_ptr()],
                None => std::ptr::null_mut(),
            };
            let _: () = msg_send![tile, setBadgeLabel: label];
        }
    }

    /// Main thread.
    pub(super) unsafe fn request_attention() {
        unsafe {
            let app = app();
            if !app.is_null() {
                let _: i64 = msg_send![app, requestUserAttention: NS_INFORMATIONAL_REQUEST];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::badge_label;

    #[test]
    fn badge_label_hides_zero_and_caps_large_counts() {
        assert_eq!(badge_label(0), None);
        assert_eq!(badge_label(1).as_deref(), Some("1"));
        assert_eq!(badge_label(99).as_deref(), Some("99"));
        assert_eq!(badge_label(100).as_deref(), Some("99+"));
    }
}
