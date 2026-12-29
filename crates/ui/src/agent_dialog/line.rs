//! "Needs you: Checkout button · Open", over the composer while the session's
//! agent waits for a dialog (docs/design/agent-dialogs.md). It reads like the
//! "Waiting on" line (`waiting_line.rs`) and sits on top of it.

use std::sync::Arc;

use gpui::{AnyElement, App, Context, SharedString, div, prelude::*, px};

use super::AskedDialog;
use crate::composer::{Composer, ComposerEvent};
use crate::theme::Theme;

/// What the line says after the title when more than one waits.
fn more(open: usize) -> Option<String> {
    (open > 1).then(|| format!("and {} more", open - 1))
}

impl Composer {
    /// The oldest dialog the selected session's agent waits on, and how many
    /// there are.
    fn open_dialog(&self, cx: &App) -> Option<(AskedDialog, usize)> {
        let state = self.state.read(cx);
        let chat_id = state.selected_chat.clone()?;
        let open = &state.session_for(&chat_id)?.open_dialogs;
        let first = open.first()?;
        let dialog = halterio_doc::dialog::find_dialog(&state.transcript, &first.id)?;
        let asked = AskedDialog {
            chat_id,
            dialog_id: first.id.clone(),
            dialog: Arc::new(dialog.clone()),
        };
        Some((asked, open.len()))
    }

    pub(crate) fn render_dialog_line(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (asked, open) = self.open_dialog(cx)?;
        let theme = Theme::of(cx).clone();
        let title = SharedString::from(asked.dialog.title.clone());
        let button = crate::settings::widgets::action_button(
            &theme,
            crate::settings::widgets::ActionTone::Filled,
        )
        .id("dialog-line-open")
        .debug_selector(|| "dialog-line-open".into())
        .aria_label(SharedString::from(format!("Open “{title}”")))
        .min_h(px(26.0))
        .py(px(2.0))
        .child("Open")
        .on_click(cx.listener(move |_, _, _, cx| {
            cx.emit(ComposerEvent::OpenDialog {
                asked: asked.clone(),
            })
        }));
        Some(
            div()
                .debug_selector(|| "dialog-line".into())
                .w_full()
                .px(px(24.0))
                .pb(px(6.0))
                .flex()
                .flex_row()
                .flex_wrap()
                .justify_center()
                .items_center()
                .gap_x(px(6.0))
                .gap_y(px(2.0))
                .text_size(crate::typography::ui_rems(13.0))
                .child(div().flex_none().child(crate::loaders::wing_spinner_mono(
                    "dialog-line-wings",
                    2.5,
                    theme.warning,
                    cx.entity_id(),
                    cx,
                )))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.text_muted)
                        .child("Needs you:"),
                )
                .child(div().min_w_0().text_color(theme.text).child(title))
                .children(
                    more(open)
                        .map(|more| div().flex_none().text_color(theme.text_muted).child(more)),
                )
                .child(div().ml(px(4.0)).flex_none().child(button))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_line_counts_what_waits_behind_the_first() {
        assert_eq!(super::more(1), None);
        assert_eq!(super::more(3).unwrap(), "and 2 more");
    }
}
