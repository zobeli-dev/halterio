//! IM23: the windows' part of "Restart to update when idle"
//! (`crate::app_update::idle_restart`). While the switch is on and an update
//! is staged, one app-wide check looks every [`idle_restart::tick`] at what
//! each main window holds, reports to the app's idle clock, and restarts the
//! app the way "Restart to update" does when nothing in any window has been
//! busy for [`idle_restart::IDLE_FOR`]. Otherwise no task runs.
//!
//! The check belongs to the app, not to a window's render: a minimized or
//! covered window may not draw for hours, and it still has to be looked at.

use std::time::Instant;

use chrono::Utc;
use gpui::{
    App, DispatchPhase, Entity, Global, IntoElement, MouseDownEvent, MouseEvent, MouseMoveEvent,
    ScrollWheelEvent, Styled as _, Task, WeakEntity, Window, canvas,
};
use halterio_proto::view::{Indicator, effective_indicator};

use super::Shell;
use crate::app_update::{AppUpdate, idle_restart};

/// What a window remembers between checks.
#[derive(Default)]
pub(super) struct IdleUpdate {
    /// The last key or pointer input while this window was in front.
    pub(super) last_input: Option<Instant>,
    /// A dialog was drawn on the last frame.
    dialog_open: bool,
}

impl IdleUpdate {
    /// Input reached the window. Only while it is in front: a pointer
    /// passing over a window behind others isn't someone working.
    pub(super) fn input(&mut self, window: &Window) {
        if window.is_window_active() {
            self.last_input = Some(Instant::now());
        }
    }

    /// What the last frame drew over the window.
    pub(super) fn set_dialog_open(&mut self, open: bool) {
        self.dialog_open = open;
    }
}

/// Pointer input anywhere in the window: moves, clicks and scrolling. The
/// listeners are the window's own, in the capture phase, so a panel that
/// occludes the root (the Files explorer) or a scroll that never moves the
/// pointer still counts. Drawn as an empty layer over the root; it takes no
/// hitbox and no space.
pub(super) fn pointer_watch(shell: WeakEntity<Shell>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            fn watch<E: MouseEvent>(shell: WeakEntity<Shell>, window: &mut Window) {
                window.on_mouse_event(move |_: &E, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = shell.update(cx, |shell, _| shell.idle_update.input(window));
                    }
                });
            }
            watch::<MouseMoveEvent>(shell.clone(), window);
            watch::<MouseDownEvent>(shell.clone(), window);
            watch::<ScrollWheelEvent>(shell, window);
        },
    )
    .absolute()
    .size_0()
}

/// The app-wide check, while armed.
#[derive(Default)]
struct Watch(Option<Task<()>>);

impl Global for Watch {}

/// Follow the updater: run the check while it is armed (switch on, update
/// staged), drop it otherwise. Call once at boot, after [`AppUpdate::init`].
pub(crate) fn init(cx: &mut App) {
    let Some(update) = AppUpdate::global(cx) else {
        return;
    };
    cx.set_global(Watch::default());
    follow(&update, cx);
    cx.observe(&update, |update, cx| follow(&update, cx)).detach();
}

fn follow(update: &Entity<AppUpdate>, cx: &mut App) {
    let armed = update.read(cx).idle_restart_armed();
    let running = cx.global::<Watch>().0.is_some();
    match (armed, running) {
        (true, false) => {
            tracing::info!(
                idle_for = ?idle_restart::idle_for(),
                "update staged: restarting into it once nothing has been busy"
            );
            let task = cx.spawn(async move |cx| {
                loop {
                    if !cx.update(check) {
                        break;
                    }
                    cx.background_executor().timer(idle_restart::tick()).await;
                }
            });
            cx.global_mut::<Watch>().0 = Some(task);
        }
        (false, true) => cx.global_mut::<Watch>().0 = None,
        _ => {}
    }
}

/// Whether a session on this computer (any computer when that's unknown)
/// has a turn running or waits on the person.
fn session_running(state: &crate::state::AppState) -> bool {
    let now = Utc::now();
    let device = state.local_device_id.as_deref();
    state.sessions.iter().any(|session| {
        device.is_none_or(|device| session.device_id == device)
            && matches!(
                effective_indicator(Some(session), now),
                Indicator::Working | Indicator::AwaitingInput
            )
    })
}

impl Shell {
    /// What in this window keeps the app from restarting now.
    pub(super) fn idle_update_busy(&self, cx: &App) -> idle_restart::Busy {
        let composers = std::iter::once(&self.composer)
            .chain(self.side_chats.values().map(|tab| &tab.composer));
        idle_restart::Busy {
            session_running: session_running(self.state.read(cx)),
            terminal_open: [&self.terminal, &self.right_terminal]
                .into_iter()
                .flatten()
                .any(|panel| panel.read(cx).any_running_tab()),
            unsent_work: composers
                .into_iter()
                .any(|composer| composer.read(cx).holds_unsent_work(cx)),
            unsaved_file: !self.all_file_edits_flushed(cx),
            dialog_open: self.idle_update.dialog_open,
            voice_live: self.voice.read(cx).is_live(),
        }
    }
}

/// One look at every main window. Any that is busy, or had input within the
/// wait, starts the wait again; when nothing has been busy for the whole
/// wait, the first window restarts the app the way "Restart to update" does.
/// False ends the check (disarmed, or restarting).
fn check(cx: &mut App) -> bool {
    let Some(update) = AppUpdate::global(cx) else {
        return false;
    };
    if !update.read(cx).idle_restart_armed() {
        return false;
    }
    let now = Instant::now();
    let windows: Vec<_> = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<Shell>())
        .collect();
    let reports: Vec<_> = windows
        .iter()
        .filter_map(|window| window.read(cx).ok())
        .map(|shell| (shell.idle_update_busy(cx), shell.idle_update.last_input))
        .collect();
    // No window to look at (all closed): nothing restarts.
    let mut due = !reports.is_empty();
    for (busy, last_input) in &reports {
        if busy.any() {
            tracing::debug!(reasons = ?busy.reasons(), "restart to update when idle: busy");
        }
        due &= update.update(cx, |update, _| update.idle_report(busy.any(), *last_input, now));
    }
    tracing::debug!(due, windows = reports.len(), "restart to update when idle: looked");
    if !due {
        return true;
    }
    let (Some(window), Some(staged)) = (windows.first(), update.read(cx).staged()) else {
        return true;
    };
    tracing::info!(
        idle_for = ?idle_restart::idle_for(),
        windows = reports.len(),
        "restarting to update: nothing has been busy"
    );
    window
        .update(cx, |shell, _, cx| shell.apply_staged_update(staged, cx))
        .ok();
    // Quitting, or the install failed (the flow says so and disarms): done.
    // Still staged means the restart was held back: keep looking.
    update.read(cx).idle_restart_armed()
}
