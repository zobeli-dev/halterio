//! Keeping the user's window in front while an agent works in another app.
//!
//! Some controls' UI Automation routes activate their window, and some apps
//! come forward on their own, a while after a step has ended. Until then the
//! user's typing would go to the wrong window. So during a step Windows is told
//! to let no program take the foreground (the user's own clicks and Alt still
//! change it, and end that). Then, and a little longer, a thread watches the
//! foreground and gives it back at once, unless it was the user who went there.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_MOUSE, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetForegroundWindow, IsWindowVisible, LSFW_LOCK, LSFW_UNLOCK,
    LockSetForegroundWindow, SetForegroundWindow,
};

use super::apps::AppRef;
use super::windows::window_pid;
use super::windows_apps::main_window;
use super::windows_lift::Rank;

/// How long after a step the app is still watched.
const AFTER: Duration = Duration::from_secs(3);
const LOOK: Duration = Duration::from_millis(10);
/// A window that comes forward this soon after a click, or a press of Alt or
/// the Windows key, was the user's choice.
const CHOSEN: Duration = Duration::from_millis(700);
/// Left, right and middle button, Alt, left and right Windows key.
const CHOOSING: [i32; 6] = [0x01, 0x02, 0x04, 0x12, 0x5B, 0x5C];

/// The newest watch; older ones end when they see they are not it.
static NEWEST: AtomicU64 = AtomicU64::new(0);

/// Apps put back since they last got keys. Being put back takes the focus from
/// the field they had it in.
static LOST_FOCUS: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

fn lost_focus(pid: u32) {
    LOST_FOCUS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(pid);
}

/// Whether `pid` has been put back since this was last asked.
pub(super) fn has_lost_focus(pid: u32) -> bool {
    LOST_FOCUS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&pid)
}

struct State {
    /// The window the user is in, as an address.
    front: usize,
    /// The app came forward: whether the user's window is back in front.
    taken: Option<bool>,
    /// When to stop; none during a step.
    until: Option<Instant>,
    /// Where the app's window belongs. Coming forward raises it, over windows
    /// of the user's beside the one in front, too.
    rank: Option<Rank>,
}

/// Watches over the user's foreground window until dropped, and `AFTER`.
pub(super) struct Front {
    state: Arc<Mutex<State>>,
    pid: u32,
    locked: bool,
}

fn foreground() -> HWND {
    // SAFETY: a plain window query.
    unsafe { GetForegroundWindow() }
}

fn owned_by(window: HWND, pid: u32) -> bool {
    // SAFETY: a plain window query.
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    window_pid(if root.is_null() { window } else { root }) == Some(pid)
}

impl Front {
    pub(super) fn watch(app: &AppRef) -> Self {
        Self::of(app, foreground())
    }

    /// `front`: the window the user is in.
    pub(super) fn of(app: &AppRef, front: HWND) -> Self {
        let state = Arc::new(Mutex::new(State {
            front: front as usize,
            taken: None,
            until: None,
            rank: main_window(app.pid as u32).map(Rank::of),
        }));
        let pid = app.pid as u32;
        let turn = NEWEST.fetch_add(1, Ordering::SeqCst) + 1;
        // The user is in the app itself: nothing to give back.
        let elsewhere = !front.is_null() && !owned_by(front, pid);
        if elsewhere {
            let state = state.clone();
            std::thread::spawn(move || keep(turn, pid, &state));
        }
        Front {
            state,
            pid,
            locked: elsewhere && lock(),
        }
    }

    /// What to tell the agent if the app came forward during the step.
    pub(super) fn note(&self, app: &AppRef) -> Option<String> {
        let now = foreground();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if now as usize != state.front && !now.is_null() && owned_by(now, self.pid) {
            state.taken = Some(give(state.front as HWND, now));
            lost_focus(self.pid);
        }
        if let Some(rank) = state.rank {
            rank.restore();
        }
        state.taken.map(|restored| {
            format!(
                ". Windows brought {} to the front for this{}",
                app.target.name,
                if restored {
                    "; the user's window was put back in front"
                } else {
                    ""
                }
            )
        })
    }
}

impl Drop for Front {
    fn drop(&mut self) {
        if self.locked {
            // SAFETY: undoes `lock`.
            unsafe { LockSetForegroundWindow(LSFW_UNLOCK) };
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.until = Some(Instant::now() + AFTER);
    }
}

/// Another window is in front.
#[derive(Debug, PartialEq, Eq)]
enum Change {
    /// The user went to some other app: that is what to keep in front now.
    Elsewhere,
    /// The user went to the app the agent works in. It is theirs.
    Joined,
    /// The app came forward by itself.
    Taken,
}

fn change(is_app: bool, since_choice: Option<Duration>) -> Change {
    match since_choice {
        _ if !is_app => Change::Elsewhere,
        Some(ago) if ago < CHOSEN => Change::Joined,
        _ => Change::Taken,
    }
}

fn keep(turn: u64, pid: u32, state: &Mutex<State>) {
    let mut chosen: Option<Instant> = None;
    while NEWEST.load(Ordering::SeqCst) == turn {
        // SAFETY: a plain query of the key table.
        if CHOOSING
            .iter()
            .any(|key| unsafe { GetAsyncKeyState(*key) } < 0)
        {
            chosen = Some(Instant::now());
        }
        let now = foreground();
        {
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            if state.until.is_some_and(|until| Instant::now() >= until) {
                return;
            }
            if !now.is_null() && now as usize != state.front {
                match change(owned_by(now, pid), chosen.map(|at| at.elapsed())) {
                    Change::Elsewhere => state.front = now as usize,
                    Change::Joined => return,
                    Change::Taken => {
                        state.taken = Some(give(state.front as HWND, now));
                        lost_focus(pid);
                        // A step puts it back itself, once it is done.
                        if let (Some(rank), Some(_)) = (state.rank, state.until) {
                            rank.restore();
                        }
                    }
                }
            }
        }
        std::thread::sleep(LOOK);
    }
}

/// Let no program take the foreground.
fn lock() -> bool {
    // SAFETY: a plain window call.
    let locked = || unsafe { LockSetForegroundWindow(LSFW_LOCK) } != 0;
    locked() || {
        have_input();
        locked()
    }
}

/// Windows lets only a program with the latest input decide about the
/// foreground. An empty mouse event makes it the engine; the pointer stays put.
fn have_input() {
    let nothing = INPUT {
        r#type: INPUT_MOUSE,
        // SAFETY: plain data, and zero is an event that does nothing.
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: one initialized event.
    unsafe { SendInput(1, &nothing, size_of::<INPUT>() as i32) };
}

/// Put `front` back in front of `now`.
fn give(front: HWND, now: HWND) -> bool {
    // SAFETY: plain window calls.
    unsafe {
        if front.is_null() || IsWindowVisible(front) == 0 {
            return false;
        }
        SetForegroundWindow(front);
        if GetForegroundWindow() == now {
            have_input();
            SetForegroundWindow(front);
        }
        GetForegroundWindow() != now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_app_that_came_by_itself_is_put_back() {
        let click = Some(Duration::from_millis(80));
        let long_ago = Some(CHOSEN * 2);
        assert_eq!(change(true, None), Change::Taken);
        assert_eq!(change(true, long_ago), Change::Taken);
        assert_eq!(change(true, click), Change::Joined);
        assert_eq!(change(false, None), Change::Elsewhere);
        assert_eq!(change(false, click), Change::Elsewhere);
    }
}
