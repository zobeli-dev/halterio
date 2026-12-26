//! `halterio <url>` while Halterio already runs: hand the link to the running
//! app instead of opening a second one. macOS does this through Launch
//! Services (`on_open_urls`). Elsewhere the running app listens: on Linux on
//! a datagram socket in its data directory, on Windows on a named pipe named
//! after it. So a clicked banner (Linux: the engine runs `halterio
//! halterio://notification/<chat>`; Windows: the toast launches that link)
//! or a `halterio://` link opens in the window that is already up. One data
//! directory, one listener: a development app and the release app keep
//! their own.

use std::path::Path;

use futures::channel::mpsc::UnboundedSender;

/// Hand `url` to the Halterio already running on `data_dir`. True when it
/// took the link, so this process has nothing left to do.
pub fn hand_off(data_dir: &Path, url: &str) -> bool {
    platform::hand_off(data_dir, url)
}

/// Receive links later launches hand off, into `urls`. Any thread.
pub fn listen(data_dir: &Path, urls: UnboundedSender<String>) {
    platform::listen(data_dir, urls);
}

/// Links are short; anything longer isn't one of ours.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
const MAX_URL: usize = 16 * 1024;

#[cfg(target_os = "linux")]
mod platform {
    use std::os::unix::net::UnixDatagram;
    use std::path::{Path, PathBuf};

    use futures::channel::mpsc::UnboundedSender;

    use super::MAX_URL;

    fn socket_path(data_dir: &Path) -> PathBuf {
        data_dir.join("open-url.sock")
    }

    pub(super) fn hand_off(data_dir: &Path, url: &str) -> bool {
        if url.len() > MAX_URL {
            return false;
        }
        let Ok(socket) = UnixDatagram::unbound() else {
            return false;
        };
        // A stale socket (the app it belonged to is gone) refuses the
        // connection, and this launch becomes the app.
        socket
            .connect(socket_path(data_dir))
            .and_then(|()| socket.send(url.as_bytes()))
            .is_ok()
    }

    pub(super) fn listen(data_dir: &Path, urls: UnboundedSender<String>) {
        let path = socket_path(data_dir);
        let _ = std::thread::Builder::new()
            .name("url-handoff".into())
            .spawn(move || {
                // Ours alone: a leftover from an app that exited is stale.
                let _ = std::fs::remove_file(&path);
                let socket = match UnixDatagram::bind(&path) {
                    Ok(socket) => socket,
                    Err(err) => {
                        tracing::debug!(error = %err, "no link handoff socket");
                        return;
                    }
                };
                let mut buffer = vec![0u8; MAX_URL];
                while let Ok(length) = socket.recv(&mut buffer) {
                    let Ok(url) = std::str::from_utf8(&buffer[..length]) else {
                        continue;
                    };
                    if urls.unbounded_send(url.to_owned()).is_err() {
                        break;
                    }
                }
                let _ = std::fs::remove_file(&path);
            });
    }
}

#[cfg(windows)]
mod platform {
    use std::io::{Read, Write};
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;

    use futures::channel::mpsc::UnboundedSender;
    use windows_sys::Win32::Foundation::{ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

    use super::MAX_URL;

    pub(super) fn hand_off(data_dir: &Path, url: &str) -> bool {
        if url.len() > MAX_URL {
            return false;
        }
        let name = super::pipe_name(data_dir);
        for _ in 0..20 {
            match std::fs::OpenOptions::new().write(true).open(&name) {
                Ok(mut pipe) => {
                    // This launch came from the user (a toast or link click)
                    // and may bring windows forward; let the app it hands
                    // the link to do so.
                    // SAFETY: plain call, no pointers.
                    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
                    return pipe.write_all(url.as_bytes()).is_ok();
                }
                // Between two of the app's pipe instances: try again.
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                // No app listens: this launch becomes the app.
                Err(_) => return false,
            }
        }
        false
    }

    /// A pipe instance, or `None` when another app already owns the name
    /// (`first`) or creation failed.
    fn create(name: &[u16], first: bool) -> Option<std::fs::File> {
        let open_mode = PIPE_ACCESS_INBOUND | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        // SAFETY: `name` is NUL-terminated; default security (the user and
        // administrators may write, others only read).
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                open_mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                0,
                MAX_URL as u32,
                0,
                std::ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return None;
        }
        // SAFETY: a fresh handle this File now owns.
        Some(unsafe { std::fs::File::from_raw_handle(handle as _) })
    }

    pub(super) fn listen(data_dir: &Path, urls: UnboundedSender<String>) {
        let name: Vec<u16> = super::pipe_name(data_dir)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let _ = std::thread::Builder::new()
            .name("url-handoff".into())
            .spawn(move || {
                let Some(mut pipe) = create(&name, true) else {
                    tracing::debug!("no link handoff pipe");
                    return;
                };
                loop {
                    use std::os::windows::io::AsRawHandle;
                    // SAFETY: `pipe` is a live server handle; no overlap.
                    let connected = unsafe {
                        ConnectNamedPipe(pipe.as_raw_handle() as _, std::ptr::null_mut()) != 0
                            || GetLastError() == ERROR_PIPE_CONNECTED
                    };
                    // The next instance first, so a launch never finds none.
                    let next = create(&name, false);
                    if connected {
                        let mut url = Vec::new();
                        // The client writes the link and closes its end,
                        // which reads as the end of the file.
                        if (&mut pipe).take(MAX_URL as u64).read_to_end(&mut url).is_ok()
                            && let Ok(url) = String::from_utf8(url)
                            && !url.is_empty()
                            && urls.unbounded_send(url).is_err()
                        {
                            return;
                        }
                    }
                    let Some(next) = next else {
                        return;
                    };
                    pipe = next;
                }
            });
    }
}

/// The pipe name for `data_dir`: a stable hash (FNV-1a, not std's, which may
/// change between builds) of its case-folded path.
#[cfg_attr(not(windows), allow(dead_code))]
fn pipe_name(data_dir: &Path) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in data_dir.to_string_lossy().to_lowercase().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!(r"\\.\pipe\halterio-open-url-{hash:016x}")
}

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use std::path::Path;

    use futures::channel::mpsc::UnboundedSender;

    pub(super) fn hand_off(_data_dir: &Path, _url: &str) -> bool {
        false
    }

    pub(super) fn listen(_data_dir: &Path, _urls: UnboundedSender<String>) {}
}

#[cfg(test)]
#[test]
fn each_data_dir_gets_its_own_pipe() {
    let release = pipe_name(Path::new(r"C:\Users\me\AppData\Local\Halterio"));
    assert!(release.starts_with(r"\\.\pipe\halterio-open-url-"), "{release}");
    assert_eq!(release, pipe_name(Path::new(r"c:\users\ME\appdata\local\halterio")));
    assert_ne!(release, pipe_name(Path::new(r"C:\Users\me\AppData\Local\Halterio Dev")));
}

#[cfg(all(test, any(target_os = "linux", windows)))]
mod tests {
    use futures::StreamExt;

    use super::*;

    #[test]
    fn a_link_reaches_the_running_app_and_a_stale_socket_does_not_take_it() {
        let dir = tempfile::tempdir().unwrap();
        // Nothing listens yet: the launch opens the app itself.
        assert!(!hand_off(dir.path(), "halterio://notification/chat-1"));
        // A socket file left by an app that exited refuses the link too.
        #[cfg(unix)]
        {
            drop(std::os::unix::net::UnixDatagram::bind(dir.path().join("open-url.sock")).unwrap());
            assert!(!hand_off(dir.path(), "halterio://notification/chat-1"));
        }

        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        listen(dir.path(), tx);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !hand_off(dir.path(), "halterio://notification/chat-1") {
            assert!(std::time::Instant::now() < deadline, "listener never bound");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let url = futures::executor::block_on(rx.next());
        assert_eq!(url.as_deref(), Some("halterio://notification/chat-1"));
    }
}
