//! Find in chat (quality-of-life Q7): the shell's half. `mod-f` opens the
//! selected chat's find bar ([`crate::transcript::find`]); `mod-g` and
//! `mod-shift-g` step through its matches from anywhere in the window while
//! the bar is open, the composer included.

use super::*;
use crate::transcript::find::{FindInChat, FindNext, FindPrevious};

impl Shell {
    /// Shortcuts over the shell's key context. The terminal keeps its keys
    /// (Ctrl-F and Ctrl-G mean something to a shell on Linux and Windows).
    pub(super) fn bind_find_keys(cx: &mut App) {
        let find = platform_combo("mod-f");
        let next = platform_combo("mod-g");
        let previous = platform_combo("mod-shift-g");
        cx.bind_keys([
            KeyBinding::new(&find, FindInChat, Some(SHELL_KEY_CONTEXT)),
            KeyBinding::new(&next, FindNext, Some(SHELL_KEY_CONTEXT)),
            KeyBinding::new(&previous, FindPrevious, Some(SHELL_KEY_CONTEXT)),
            KeyBinding::new(&find, gpui::NoAction, Some("Terminal")),
            KeyBinding::new(&next, gpui::NoAction, Some("Terminal")),
            KeyBinding::new(&previous, gpui::NoAction, Some("Terminal")),
        ]);
    }

    pub(super) fn on_find_in_chat(
        &mut self,
        _: &FindInChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.route, Route::Chat)
            || self.overlay_owns_keyboard(cx)
            || self.state.read(cx).selected_chat.is_none()
        {
            cx.propagate();
            return;
        }
        self.close_shortcut_sheet(cx);
        self.transcript
            .update(cx, |transcript, cx| transcript.open_find(window, cx));
    }

    pub(super) fn on_find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step_find(true, cx);
    }

    pub(super) fn on_find_previous(
        &mut self,
        _: &FindPrevious,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_find(false, cx);
    }

    fn step_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !matches!(self.route, Route::Chat) || !self.transcript.read(cx).find_is_open() {
            cx.propagate();
            return;
        }
        self.transcript
            .update(cx, |transcript, cx| transcript.find_step(forward, cx));
    }
}
