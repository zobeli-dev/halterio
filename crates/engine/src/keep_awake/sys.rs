//! The OS sleep hold behind [`super::KeepAwake`]. Each [`Held`] keeps idle
//! system sleep away until it is dropped; the display may still sleep. All
//! calls happen on the keep-awake thread (Windows' state is per thread).

/// Whether this platform has a hold at all.
pub(super) const SUPPORTED: bool = cfg!(any(target_os = "macos", windows, target_os = "linux"));

#[cfg(target_os = "macos")]
pub(super) use macos::Held;

#[cfg(windows)]
pub(super) use win::Held;

#[cfg(target_os = "linux")]
pub(super) use linux::Held;

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub(super) use other::Held;

/// What `pmset -g assertions` and `systemd-inhibit --list` show.
#[cfg_attr(windows, allow(dead_code))]
const REASON: &str = "Halterio is keeping this computer awake";

/// An IOKit `PreventUserIdleSystemSleep` assertion.
#[cfg(target_os = "macos")]
mod macos {
    use core_foundation::base::TCFType;
    use core_foundation::string::{CFString, CFStringRef};

    type IOPMAssertionID = u32;
    type IOReturn = i32;
    const K_IOPM_ASSERTION_LEVEL_ON: u32 = 255;
    const K_IO_RETURN_SUCCESS: IOReturn = 0;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(
            assertion_type: CFStringRef,
            level: u32,
            name: CFStringRef,
            id: *mut IOPMAssertionID,
        ) -> IOReturn;
        fn IOPMAssertionRelease(id: IOPMAssertionID) -> IOReturn;
    }

    pub(in crate::keep_awake) struct Held(IOPMAssertionID);

    impl Held {
        pub(in crate::keep_awake) fn acquire() -> Result<Self, String> {
            let kind = CFString::from_static_string("PreventUserIdleSystemSleep");
            let name = CFString::new(super::REASON);
            let mut id: IOPMAssertionID = 0;
            // SAFETY: both strings outlive the call, and `id` is a valid out
            // pointer.
            let result = unsafe {
                IOPMAssertionCreateWithName(
                    kind.as_concrete_TypeRef(),
                    K_IOPM_ASSERTION_LEVEL_ON,
                    name.as_concrete_TypeRef(),
                    &mut id,
                )
            };
            if result == K_IO_RETURN_SUCCESS {
                Ok(Self(id))
            } else {
                Err(format!("IOPMAssertionCreateWithName returned {result:#x}"))
            }
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            // SAFETY: `self.0` came from a successful create and is released
            // once.
            let result = unsafe { IOPMAssertionRelease(self.0) };
            if result != K_IO_RETURN_SUCCESS {
                tracing::warn!("IOPMAssertionRelease returned {result:#x}");
            }
        }
    }
}

/// `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` on the
/// keep-awake thread. Leaving out `ES_DISPLAY_REQUIRED` lets the display
/// sleep.
#[cfg(windows)]
mod win {
    use windows_sys::Win32::System::Power::{
        ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };

    pub(in crate::keep_awake) struct Held(());

    impl Held {
        pub(in crate::keep_awake) fn acquire() -> Result<Self, String> {
            // SAFETY: plain flags; affects only the calling thread.
            let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
            if previous == 0 {
                Err(format!(
                    "SetThreadExecutionState failed: {}",
                    std::io::Error::last_os_error()
                ))
            } else {
                Ok(Self(()))
            }
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            // SAFETY: as above; dropped on the thread that acquired it.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        }
    }
}

/// A systemd-logind `idle` inhibitor (`block`), held by the file descriptor
/// logind hands back. `idle` stops automatic idle suspend; a closed lid and
/// an explicit suspend still go through.
#[cfg(target_os = "linux")]
mod linux {
    use zbus::blocking::Connection;
    use zbus::zvariant::OwnedFd;

    pub(in crate::keep_awake) struct Held {
        _fd: OwnedFd,
    }

    impl Held {
        pub(in crate::keep_awake) fn acquire() -> Result<Self, String> {
            let connection =
                Connection::system().map_err(|e| format!("no system D-Bus, so no logind: {e}"))?;
            let reply = connection
                .call_method(
                    Some("org.freedesktop.login1"),
                    "/org/freedesktop/login1",
                    Some("org.freedesktop.login1.Manager"),
                    "Inhibit",
                    &("idle", "Halterio", super::REASON, "block"),
                )
                .map_err(|e| format!("logind refused an idle inhibitor: {e}"))?;
            let fd: OwnedFd = reply
                .body()
                .deserialize()
                .map_err(|e| format!("logind's inhibitor reply: {e}"))?;
            Ok(Self { _fd: fd })
        }
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod other {
    pub(in crate::keep_awake) struct Held;

    impl Held {
        pub(in crate::keep_awake) fn acquire() -> Result<Self, String> {
            Err("no sleep hold on this system".into())
        }
    }
}
