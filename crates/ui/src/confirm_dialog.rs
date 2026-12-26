//! One confirm dialog for every "Are you sure?" question (Delete session?,
//! Remove project? in the sidebar and in Settings), so they read and behave
//! the same: a title, a sentence, Cancel and the action; the action button
//! takes focus when the dialog opens, so Enter confirms (GPUI clicks a
//! focused button on Enter or Space), Tab reaches Cancel, and Escape cancels.

use crate::popover;
use crate::theme::Theme;
use gpui::{
    AnyElement, Context, FocusHandle, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};

/// How the confirm button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmTone {
    /// Deletes or removes something: the red fill.
    Danger,
    Primary,
}

/// What a confirm dialog says. `id` prefixes its element ids:
/// `{id}-dialog`, `{id}-cancel`, `{id}-confirm`.
pub struct ConfirmDialog {
    pub id: &'static str,
    pub title: SharedString,
    pub body: SharedString,
    pub confirm: SharedString,
    pub tone: ConfirmTone,
}

/// The focus handles a view keeps for its confirm dialog (one dialog at a
/// time per view).
#[derive(Default)]
pub struct ConfirmFocus {
    handles: Option<(FocusHandle, FocusHandle)>,
}

impl ConfirmFocus {
    /// (cancel, confirm).
    fn handles(&mut self, cx: &mut gpui::App) -> (FocusHandle, FocusHandle) {
        self.handles
            .get_or_insert_with(|| {
                (
                    cx.focus_handle().tab_index(0).tab_stop(true),
                    cx.focus_handle().tab_index(0).tab_stop(true),
                )
            })
            .clone()
    }
}

/// The dialog as a modal overlay. `on_confirm` runs on a click, or Enter
/// with the confirm button focused; `on_cancel` on Cancel or Escape.
#[allow(clippy::too_many_arguments)]
pub fn confirm_dialog<V: 'static>(
    dialog: ConfirmDialog,
    focus: &mut ConfirmFocus,
    viewport: gpui::Size<Pixels>,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<V>,
    on_confirm: impl Fn(&mut V, &mut Context<V>) + 'static,
    on_cancel: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> AnyElement {
    let (cancel_focus, confirm_focus) = focus.handles(cx);
    // Opening (or focus wandering out of the modal, a Tab past its last
    // button) puts focus on the action.
    if !cancel_focus.is_focused(window) && !confirm_focus.is_focused(window) {
        window.focus(&confirm_focus, cx);
    }
    let on_cancel = std::rc::Rc::new(on_cancel);
    let cancel_key = on_cancel.clone();
    let cancel_click = on_cancel.clone();
    let ConfirmDialog {
        id,
        title,
        body,
        confirm,
        tone,
    } = dialog;
    let confirm_button = match tone {
        ConfirmTone::Danger => popover::btn_danger(theme, &confirm),
        ConfirmTone::Primary => popover::btn_primary(theme, &confirm),
    };
    let card = popover::dialog_card(theme)
        .id(SharedString::from(format!("{id}-card")))
        .role(gpui::Role::Dialog)
        .aria_label(title.clone())
        .on_key_down(cx.listener(move |view, event: &gpui::KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                cancel_key(view, cx);
            }
        }))
        .child(popover::dialog_title(theme, &title))
        .child(div().mt(px(6.0)).child(popover::dialog_body(theme, body)))
        .child(
            div()
                .mt(px(16.0))
                .flex()
                .flex_row()
                .justify_end()
                .gap(px(8.0))
                .child(
                    popover::btn_ghost(theme, "Cancel", format!("{id}-cancel"))
                        .id(SharedString::from(format!("{id}-cancel")))
                        .track_focus(&cancel_focus)
                        .on_click(cx.listener(move |view, _, _, cx| cancel_click(view, cx))),
                )
                .child(
                    confirm_button
                        .id(SharedString::from(format!("{id}-confirm")))
                        .track_focus(&confirm_focus)
                        .on_click(cx.listener(move |view, _, _, cx| on_confirm(view, cx))),
                ),
        )
        .into_any_element();
    popover::modal(SharedString::from(format!("{id}-dialog")), viewport, card)
}
