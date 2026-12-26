//! The Annotate shortcut as a system-wide hot key that reports both its press
//! and its release: a tap starts or stops a recording, holding it draws.
//!
//! macOS: a Carbon hot key (no permission needed; the key never reaches the
//! app in front). The handler passes on hot keys that aren't its own, since
//! the application event target is shared. Windows: `RegisterHotKey` on a
//! thread of its own, the release polled (`windows_hotkey.rs`).
//!
//! Linux: an X11 key grab, the GlobalShortcuts portal on Wayland, or
//! `halterio annotate` commands (`hotkey_linux.rs`).
use futures::channel::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Down,
    Up,
}

/// A shortcut Annotate can register: a key with optional modifiers. Function
/// keys may stand alone; other keys need a modifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Combo {
    pub key: String,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
}

impl Combo {
    pub fn parse(combo: &str) -> Option<Self> {
        let stroke = gpui::Keystroke::parse(&crate::settings::platform_combo(combo)).ok()?;
        let m = stroke.modifiers;
        let key = stroke.key;
        let function = key
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=20).contains(&n));
        let plain = key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric();
        let modified = m.control || m.alt || m.platform;
        (function || (plain && modified)).then_some(Self {
            key,
            control: m.control,
            alt: m.alt,
            shift: m.shift,
            platform: m.platform,
        })
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::ptr;

    use futures::channel::mpsc;

    use super::{Combo, Key};
    use super::super::keycodes::{EVENT_NOT_HANDLED, hot_key_signature, shortcut_keycode};

    const COMMAND_KEY: u32 = 1 << 8;
    const SHIFT_KEY: u32 = 1 << 9;
    const OPTION_KEY: u32 = 1 << 11;
    const CONTROL_KEY: u32 = 1 << 12;
    const EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
    const EVENT_HOT_KEY_PRESSED: u32 = 5;
    const EVENT_HOT_KEY_RELEASED: u32 = 6;
    const SIGNATURE: u32 = u32::from_be_bytes(*b"HANN");

    type EventTargetRef = *mut c_void;
    type EventRef = *mut c_void;
    type EventHotKeyRef = *mut c_void;

    #[repr(C)]
    struct EventTypeSpec {
        event_class: u32,
        event_kind: u32,
    }
    #[repr(C)]
    struct EventHotKeyId {
        signature: u32,
        id: u32,
    }

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn GetApplicationEventTarget() -> EventTargetRef;
        fn GetEventKind(event: EventRef) -> u32;
        fn InstallEventHandler(
            target: EventTargetRef,
            handler: Option<unsafe extern "C" fn(*mut c_void, EventRef, *mut c_void) -> i32>,
            event_type_count: u32,
            event_types: *const EventTypeSpec,
            user_data: *mut c_void,
            out_handler: *mut *mut c_void,
        ) -> i32;
        fn RegisterEventHotKey(
            key_code: u32,
            modifiers: u32,
            hot_key_id: EventHotKeyId,
            target: EventTargetRef,
            options: u32,
            out_ref: *mut EventHotKeyRef,
        ) -> i32;
        fn UnregisterEventHotKey(hot_key: EventHotKeyRef) -> i32;
    }

    struct Registration {
        target: EventTargetRef,
        hot_key: EventHotKeyRef,
        combo: Option<Combo>,
    }

    thread_local! {
        // Carbon registration always runs on GPUI's main thread.
        static REGISTRATION: RefCell<Option<Registration>> = const { RefCell::new(None) };
    }

    unsafe extern "C" fn handler(
        _call: *mut c_void,
        event: EventRef,
        user_data: *mut c_void,
    ) -> i32 {
        if hot_key_signature(event) != Some(SIGNATURE) || user_data.is_null() {
            return EVENT_NOT_HANDLED;
        }
        let key = match unsafe { GetEventKind(event) } {
            EVENT_HOT_KEY_PRESSED => Key::Down,
            EVENT_HOT_KEY_RELEASED => Key::Up,
            _ => return EVENT_NOT_HANDLED,
        };
        let sender = unsafe { &*user_data.cast::<mpsc::UnboundedSender<Key>>() };
        let _ = sender.unbounded_send(key);
        0
    }

    pub(super) fn start() -> Option<mpsc::UnboundedReceiver<Key>> {
        let (tx, rx) = mpsc::unbounded();
        let sender = Box::into_raw(Box::new(tx)).cast::<c_void>();
        let types = [
            EventTypeSpec {
                event_class: EVENT_CLASS_KEYBOARD,
                event_kind: EVENT_HOT_KEY_PRESSED,
            },
            EventTypeSpec {
                event_class: EVENT_CLASS_KEYBOARD,
                event_kind: EVENT_HOT_KEY_RELEASED,
            },
        ];
        let target = unsafe { GetApplicationEventTarget() };
        let status = unsafe {
            InstallEventHandler(
                target,
                Some(handler),
                2,
                types.as_ptr(),
                sender,
                ptr::null_mut(),
            )
        };
        if status != 0 {
            unsafe { drop(Box::from_raw(sender.cast::<mpsc::UnboundedSender<Key>>())) };
            tracing::warn!(status, "Annotate shortcut handler unavailable");
            return None;
        }
        REGISTRATION.with(|r| {
            *r.borrow_mut() = Some(Registration {
                target,
                hot_key: ptr::null_mut(),
                combo: None,
            })
        });
        Some(rx)
    }

    /// Registers `combo` in place of the current one; `None` releases it.
    /// False when the system refused it (another app holds it).
    pub(super) fn register(combo: Option<&Combo>) -> bool {
        REGISTRATION.with(|r| {
            let mut r = r.borrow_mut();
            let Some(r) = r.as_mut() else {
                return false;
            };
            if r.combo.as_ref() == combo && (combo.is_none() || !r.hot_key.is_null()) {
                return true;
            }
            if !r.hot_key.is_null() {
                unsafe { UnregisterEventHotKey(r.hot_key) };
                r.hot_key = ptr::null_mut();
            }
            r.combo = combo.cloned();
            let Some(combo) = combo else {
                return true;
            };
            let Some(code) = shortcut_keycode(&combo.key) else {
                return false;
            };
            let modifiers = (if combo.control { CONTROL_KEY } else { 0 })
                | (if combo.alt { OPTION_KEY } else { 0 })
                | (if combo.shift { SHIFT_KEY } else { 0 })
                | (if combo.platform { COMMAND_KEY } else { 0 });
            let status = unsafe {
                RegisterEventHotKey(
                    code,
                    modifiers,
                    EventHotKeyId {
                        signature: SIGNATURE,
                        id: 1,
                    },
                    r.target,
                    0,
                    &mut r.hot_key,
                )
            };
            if status != 0 {
                tracing::warn!(status, "Annotate shortcut unavailable");
                r.hot_key = ptr::null_mut();
            }
            status == 0
        })
    }
}

#[cfg(windows)]
use super::windows_hotkey as platform;

#[cfg(target_os = "linux")]
#[path = "hotkey_linux.rs"]
pub(crate) mod platform;

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use super::{Combo, Key};
    use futures::channel::mpsc;

    pub(super) fn start() -> Option<mpsc::UnboundedReceiver<Key>> {
        None
    }
    pub(super) fn register(_combo: Option<&Combo>) -> bool {
        false
    }
}

/// Installs the handler once, on the main thread. `None` where unsupported.
pub(crate) fn start() -> Option<mpsc::UnboundedReceiver<Key>> {
    platform::start()
}

/// Registers the shortcut (or none). Main thread only.
pub(crate) fn register(combo: Option<&Combo>) -> bool {
    platform::register(combo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_keys_may_stand_alone_but_letters_need_a_modifier() {
        assert!(Combo::parse("f9").is_some());
        assert!(Combo::parse("s").is_none());
        assert!(Combo::parse("shift-s").is_none());
        let combo = Combo::parse("alt-shift-s").unwrap();
        assert!(combo.alt && combo.shift && !combo.control);
        assert_eq!(combo.key, "s");
    }
}
