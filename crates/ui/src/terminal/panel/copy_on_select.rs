//! Copy on select (IM19): with Settings → General → Terminal → "Copy on
//! select" on, finishing a selection in the terminal copies it, the way
//! xterm-style terminals do. Off by default.
//!
//! It copies when a selection gesture ends, never on a bare click. A press
//! alone does not select: it only arms the gesture, and the selection begins
//! once the pointer travels past [`SELECTION_DRAG_THRESHOLD`] (see
//! `SelectionDrag`). So the click that focuses the panel, even with a pixel
//! of hand movement, copies nothing and leaves the clipboard alone. Double-
//! and triple-click (word and line) selections are complete on the press and
//! copy on release.

use super::*;
use crate::settings::widgets;

/// Whether releasing the pointer copies: the setting is on, the gesture
/// really selected (it passed the drag threshold, or was a word or line
/// click), and the selection holds text.
pub(super) fn copies(enabled: bool, gesture_selected: bool, has_text: bool) -> bool {
    enabled && gesture_selected && has_text
}

impl TerminalPanel {
    /// The end of a left-button gesture; `armed` is whether it selected.
    pub(super) fn copy_on_select(&mut self, armed: bool, cx: &mut Context<Self>) {
        let enabled = crate::settings::terminal_copy_on_select(cx);
        if !enabled || !armed {
            return;
        }
        let has_text = self
            .with_active_emulator(cx, |emu| emu.has_selection())
            .unwrap_or(false);
        if copies(enabled, armed, has_text) {
            self.copy_selection(cx);
        }
    }
}

/// The row in Settings → General → Terminal.
pub(crate) fn settings_row(theme: &Theme, first: bool, cx: &App) -> gpui::AnyElement {
    let on = crate::settings::terminal_copy_on_select(cx);
    widgets::card_row(theme, first)
        .child(
            div()
                .flex_1()
                .min_w(px(160.0))
                .child(widgets::row_title(theme, "Copy on select"))
                .child(widgets::meta_line(
                    theme,
                    vec![
                        div()
                            .child("Selecting text in a terminal copies it.")
                            .into_any_element(),
                    ],
                )),
        )
        .child(
            widgets::toggle_switch(theme, on, "terminal-copy-on-select")
                .id("terminal-copy-on-select-toggle")
                .debug_selector(|| "terminal-copy-on-select-toggle".into())
                .tab_index(0)
                .role(gpui::Role::Switch)
                .aria_label("Copy on select")
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .focus_visible({
                    let accent = theme.accent;
                    move |s| s.border_2().border_color(accent)
                })
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    crate::settings::update(crate::settings::SavePolicy::Debounced, cx, |s| {
                        s.terminal_copy_on_select = !on;
                    });
                    cx.refresh_windows();
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, point};

    #[test]
    fn copies_only_a_real_selection_with_the_setting_on() {
        assert!(copies(true, true, true));
        assert!(!copies(false, true, true), "off by default");
        assert!(
            !copies(true, false, true),
            "a click under the drag threshold"
        );
        assert!(!copies(true, true, false), "an empty selection");
    }

    #[gpui::test]
    fn a_focusing_click_never_copies_and_a_drag_does(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            let mut settings = crate::settings::UiSettings::default();
            settings.terminal_copy_on_select = true;
            crate::settings::init(settings, dir.path(), cx);
        });
        let (panel, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.selected_chat = Some("chat".into());
                state
            });
            let mut panel = TerminalPanel::new(state, cx);
            panel.fixture_terminal("chat", "Shell", b"hello world", cx);
            panel
        });
        cx.update(|window, cx| window.draw(cx).clear());
        let geometry = panel.read_with(cx, |panel, _| panel.geometry.unwrap());
        let cell = |col: f32| {
            point(
                geometry.origin.x + px(geometry.cell_w * col),
                geometry.origin.y + px(geometry.line_h * 0.5),
            )
        };
        let none = Modifiers::default();
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));

        // A click with a pixel of wobble: under the 2px threshold.
        cx.simulate_mouse_down(cell(0.2), MouseButton::Left, none);
        let wobble = point(
            cell(0.2).x + px(SELECTION_DRAG_THRESHOLD - 1.0),
            cell(0.2).y,
        );
        cx.simulate_mouse_move(wobble, MouseButton::Left, none);
        cx.simulate_mouse_up(wobble, MouseButton::Left, none);
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("before")
        );

        // A drag across "hello".
        cx.simulate_mouse_down(cell(0.2), MouseButton::Left, none);
        cx.simulate_mouse_move(cell(4.8), MouseButton::Left, none);
        cx.simulate_mouse_up(cell(4.8), MouseButton::Left, none);
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("hello")
        );

        // With the setting off, the same drag leaves the clipboard alone.
        cx.update(|_, cx| {
            crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |s| {
                s.terminal_copy_on_select = false;
            });
        });
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("kept".into()));
        cx.simulate_mouse_down(cell(6.2), MouseButton::Left, none);
        cx.simulate_mouse_move(cell(10.8), MouseButton::Left, none);
        cx.simulate_mouse_up(cell(10.8), MouseButton::Left, none);
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("kept")
        );
    }
}
