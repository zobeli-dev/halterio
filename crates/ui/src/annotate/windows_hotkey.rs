//! Windows: the Annotate shortcut as a `RegisterHotKey` hot key that reports
//! its press and its release.
//!
//! After Scrawl's Windows port (MIT, `docs/windows.md` there): hot keys
//! belong to the thread that registers them, so one thread of its own
//! registers the shortcut and waits for `WM_HOTKEY` (a registered shortcut
//! never reaches the app in front). Windows sends no message when a hot key
//! is let go, so after a press the thread polls the key's physical state
//! (`GetAsyncKeyState`) until it's up. While Alt or Win is still held it
//! taps an unassigned key, so letting go of it doesn't open the menu bar of
//! the app in front (or the Start menu). No hook is installed: Annotate
//! reads the pointer, buttons and Shift by polling (`halterio-annotate`).
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Duration;

use futures::channel::mpsc as channel;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, KEYEVENTF_KEYUP, RegisterHotKey, SendInput, UnregisterHotKey, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY,
};

use super::hotkey::{Combo, Key};
use super::windows_keys as keys;

const HOTKEY_ID: i32 = 0x4E41;
/// Posted to the hot-key thread when a registration request waits.
const WM_REGISTER: u32 = WM_APP + 0x41;
/// How often a held shortcut is checked for release.
const POLL: Duration = Duration::from_millis(8);

struct Request {
    combo: Option<Combo>,
    reply: mpsc::Sender<bool>,
}

static THREAD: AtomicU32 = AtomicU32::new(0);
static REQUESTS: OnceLock<Mutex<mpsc::Sender<Request>>> = OnceLock::new();

fn key_down(key: u16) -> bool {
    // SAFETY: a plain key state query.
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

fn keyboard(key: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(key),
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// While Alt or Win is held, taps an unassigned key (see the module doc).
fn mask_menu_key() {
    if [keys::VK_MENU, keys::VK_LWIN, keys::VK_RWIN]
        .into_iter()
        .any(key_down)
    {
        let tap = [
            keyboard(keys::VK_MASK, KEYBD_EVENT_FLAGS(0)),
            keyboard(keys::VK_MASK, KEYEVENTF_KEYUP),
        ];
        // SAFETY: two well-formed keyboard inputs.
        unsafe { SendInput(&tap, std::mem::size_of::<INPUT>() as i32) };
    }
}

/// The hot-key thread's registration: the combo and its virtual key.
#[derive(Default)]
struct Registered {
    combo: Option<(Combo, u16)>,
}

impl Registered {
    fn set(&mut self, combo: Option<Combo>) -> bool {
        if let Some((current, _)) = &self.combo {
            if combo.as_ref() == Some(current) {
                return true;
            }
            // SAFETY: registered by this thread.
            let _ = unsafe { UnregisterHotKey(None, HOTKEY_ID) };
            self.combo = None;
        }
        let Some(combo) = combo else {
            return true;
        };
        let Some(key) = keys::virtual_key(&combo.key) else {
            return false;
        };
        let modifiers = HOT_KEY_MODIFIERS(keys::modifiers(&combo));
        // SAFETY: a thread hot key; WM_HOTKEY comes to this thread's queue.
        let registered =
            unsafe { RegisterHotKey(None, HOTKEY_ID, modifiers, u32::from(key)) }.is_ok();
        if registered {
            self.combo = Some((combo, key));
        } else {
            tracing::warn!(key = %combo.key, "Annotate shortcut unavailable");
        }
        registered
    }
}

fn answer(requests: &mpsc::Receiver<Request>, registered: &mut Registered) {
    while let Ok(request) = requests.try_recv() {
        let _ = request.reply.send(registered.set(request.combo));
    }
}

fn run(requests: mpsc::Receiver<Request>, keys_tx: channel::UnboundedSender<Key>) {
    let mut registered = Registered::default();
    let mut msg = MSG::default();
    // SAFETY: a plain message loop on this thread.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        match msg.message {
            WM_REGISTER => answer(&requests, &mut registered),
            WM_HOTKEY if msg.wParam.0 as i32 == HOTKEY_ID => {
                let Some((_, key)) = &registered.combo else {
                    continue;
                };
                let key = *key;
                if keys_tx.unbounded_send(Key::Down).is_err() {
                    break;
                }
                mask_menu_key();
                // Held: wait for the release, still answering requests.
                while key_down(key) {
                    std::thread::sleep(POLL);
                    // SAFETY: peeks this thread's own queue.
                    while unsafe {
                        PeekMessageW(&mut msg, None, WM_REGISTER, WM_REGISTER, PM_REMOVE)
                    }
                    .as_bool()
                    {
                        answer(&requests, &mut registered);
                    }
                }
                mask_menu_key();
                if keys_tx.unbounded_send(Key::Up).is_err() {
                    break;
                }
            }
            _ => {}
        }
    }
    registered.set(None);
}

pub(super) fn start() -> Option<channel::UnboundedReceiver<Key>> {
    let (keys_tx, keys_rx) = channel::unbounded();
    let (requests_tx, requests_rx) = mpsc::channel();
    if REQUESTS.set(Mutex::new(requests_tx)).is_err() {
        return None;
    }
    let (ready_tx, ready_rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("annotate-hotkey".into())
        .spawn(move || {
            let mut msg = MSG::default();
            // Makes the thread's queue before anyone posts to it.
            // SAFETY: peeks this thread's own queue.
            let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) };
            THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
            let _ = ready_tx.send(());
            run(requests_rx, keys_tx);
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "Annotate shortcut thread didn't start");
        return None;
    }
    ready_rx.recv_timeout(Duration::from_secs(2)).ok()?;
    Some(keys_rx)
}

/// Registers `combo` in place of the current one; `None` releases it. False
/// when Windows refused it (another app holds it).
pub(super) fn register(combo: Option<&Combo>) -> bool {
    let thread = THREAD.load(Ordering::Acquire);
    let Some(requests) = REQUESTS.get() else {
        return false;
    };
    if thread == 0 {
        return false;
    }
    let (reply, answer) = mpsc::channel();
    let sent = requests
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .send(Request {
            combo: combo.cloned(),
            reply,
        })
        .is_ok();
    // SAFETY: posts to the hot-key thread's queue.
    if !sent || unsafe { PostThreadMessageW(thread, WM_REGISTER, WPARAM(0), LPARAM(0)) }.is_err() {
        return false;
    }
    answer.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

/// Needs a Windows desktop session (CI's Windows runner has one):
/// `cargo test -p halterio-ui --lib annotate -- --ignored`.
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn next(keys: &mut channel::UnboundedReceiver<Key>) -> Option<Key> {
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            if let Ok(key) = keys.try_recv() {
                return Some(key);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    fn send(key: u16, flags: KEYBD_EVENT_FLAGS) {
        // SAFETY: one well-formed keyboard input.
        unsafe { SendInput(&[keyboard(key, flags)], std::mem::size_of::<INPUT>() as i32) };
    }

    #[test]
    #[ignore = "needs a Windows desktop session"]
    fn the_shortcut_reports_its_press_and_release() {
        let mut keys = start().expect("the hot-key thread");
        // F8 alone: nothing else on a CI desktop holds it.
        let combo = Combo::parse("f8").unwrap();
        assert!(register(Some(&combo)));
        let f8 = keys::virtual_key("f8").unwrap();
        send(f8, KEYBD_EVENT_FLAGS(0));
        assert_eq!(next(&mut keys), Some(Key::Down));
        // Held: no release yet.
        std::thread::sleep(Duration::from_millis(150));
        assert!(keys.try_recv().is_err());
        send(f8, KEYEVENTF_KEYUP);
        assert_eq!(next(&mut keys), Some(Key::Up));
        // Another combo replaces it; none releases it.
        assert!(register(Combo::parse("ctrl-alt-s").as_ref()));
        assert!(register(None));
        send(f8, KEYBD_EVENT_FLAGS(0));
        send(f8, KEYEVENTF_KEYUP);
        std::thread::sleep(Duration::from_millis(150));
        assert!(keys.try_recv().is_err());
    }
}
