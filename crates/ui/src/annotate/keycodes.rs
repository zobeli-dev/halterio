//! macOS key codes for Annotate's Carbon hot key: named keys, function keys,
//! and printed keys resolved against the active keyboard layout.
use std::ffi::c_void;
use std::ptr;

use core_foundation::base::{CFRelease, CFTypeRef};
use core_foundation::string::CFStringRef;

type EventRef = *mut c_void;

#[repr(C)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> CFTypeRef;
    fn TISGetInputSourceProperty(source: CFTypeRef, property: CFStringRef) -> *const c_void;
    static kTISPropertyUnicodeKeyLayoutData: CFStringRef;
    fn UCKeyTranslate(
        layout: *const c_void,
        key_code: u16,
        action: u16,
        modifiers: u32,
        keyboard_type: u32,
        options: u32,
        dead_key_state: *mut u32,
        max_length: usize,
        actual_length: *mut usize,
        output: *mut u16,
    ) -> i32;
    fn LMGetKbdType() -> u16;
    fn GetEventParameter(
        event: EventRef,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        buffer_size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> i32;
}

pub(crate) fn shortcut_keycode(key: &str) -> Option<u32> {
    let named = match key {
        "space" => 49,
        "tab" => 48,
        "enter" => 36,
        "backspace" => 51,
        "delete" => 117,
        "insert" => 114,
        "up" => 126,
        "down" => 125,
        "left" => 123,
        "right" => 124,
        "home" => 115,
        "end" => 119,
        "pageup" => 116,
        "pagedown" => 121,
        _ => {
            if let Some(index) = key.strip_prefix('f').and_then(|n| n.parse::<usize>().ok()) {
                return index.checked_sub(1).and_then(|index| {
                    [
                        122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106,
                        64, 79, 80, 90,
                    ]
                    .get(index)
                    .copied()
                });
            }
            return layout_keycode(key);
        }
    };
    Some(named)
}

fn layout_keycode(key: &str) -> Option<u32> {
    // Resolve the printed key against the active ASCII-capable layout. A US
    // positional table would capture Q when an AZERTY user records A.
    unsafe {
        let source = TISCopyCurrentASCIICapableKeyboardLayoutInputSource();
        if source.is_null() {
            return None;
        }
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        let result = if data.is_null() {
            None
        } else {
            let layout = core_foundation::data::CFDataGetBytePtr(data.cast()).cast();
            let mut found = None;
            'levels: for modifiers in [0, 2] {
                for code in 0..128_u16 {
                    let mut output = [0_u16; 4];
                    let mut length = 0;
                    let mut dead = 0;
                    if UCKeyTranslate(
                        layout,
                        code,
                        0,
                        modifiers,
                        u32::from(LMGetKbdType()),
                        1,
                        &mut dead,
                        output.len(),
                        &mut length,
                        output.as_mut_ptr(),
                    ) == 0
                        && length <= output.len()
                        && String::from_utf16_lossy(&output[..length]).to_lowercase() == key
                    {
                        found = Some(u32::from(code));
                        break 'levels;
                    }
                }
            }
            found
        };
        CFRelease(source);
        result
    }
}

/// `eventNotHandledErr`: lets the next handler on the application target see the event.
pub(crate) const EVENT_NOT_HANDLED: i32 = -9874;

/// The signature of the hot key a Carbon hot-key event is for. Handlers share
/// the application target, so each must pass on hot keys that aren't its own.
pub(crate) fn hot_key_signature(event: *mut c_void) -> Option<u32> {
    const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
    const HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
    let mut id = EventHotKeyId {
        signature: 0,
        id: 0,
    };
    let status = unsafe {
        GetEventParameter(
            event,
            DIRECT_OBJECT,
            HOT_KEY_ID,
            ptr::null_mut(),
            std::mem::size_of::<EventHotKeyId>(),
            ptr::null_mut(),
            (&mut id as *mut EventHotKeyId).cast(),
        )
    };
    (status == 0).then_some(id.signature)
}
