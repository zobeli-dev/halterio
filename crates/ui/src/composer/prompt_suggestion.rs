//! The suggested next prompt (docs/design/prompt-suggestions.md): after a
//! turn, the empty composer shows what the person may want to say next where
//! its placeholder was, with a Tab key at the end of the row. Tab, → or a
//! click on the key puts it in the composer to edit or send; typing replaces
//! it, and Escape puts it away. Nothing is ever sent by itself.

use gpui::{Context, KeyDownEvent, SharedString, div, prelude::*, px};

use super::{Composer, ComposerInput, ComposerInputEvent};
use crate::theme::Theme;

impl ComposerInput {
    /// The suggestion Tab would take now: one is on offer and nothing is
    /// typed (nor half typed, with an input method).
    pub(super) fn takeable_suggestion(&self) -> bool {
        self.suggestion.is_some() && self.content.is_empty() && self.marked_range.is_none()
    }

    /// Tab or → in the composer. `true` when it took the suggestion.
    pub(super) fn take_suggestion(&mut self, cx: &mut Context<Self>) -> bool {
        let takes = self.takeable_suggestion() && !self.mention_open;
        if takes {
            cx.emit(ComposerInputEvent::SuggestionTaken);
        }
        takes
    }
}

impl Composer {
    /// The suggestion to show in place of the resting placeholder. Only where
    /// that placeholder would show and a message could follow the reply: not
    /// while the agent works, a question or card waits, or something is
    /// already staged to send.
    pub(super) fn offered_suggestion(&self, cx: &gpui::App) -> Option<SharedString> {
        let state = self.state.read(cx);
        let chat_id = state.selected_chat.as_deref()?;
        let suggestion = state.prompt_suggestion.as_ref()?;
        let text = halterio_doc::offered_suggestion(Some(suggestion), &state.transcript)?;
        let free = state.sidebar_preferences.prompt_suggestions.on
            && self.dismissed_suggestion.as_deref() != Some(suggestion.after.as_str())
            && self.wizard.is_none()
            && self.editing_queued.is_none()
            && self.message_edit.is_none()
            && !self.goal_mode.contains(&self.current_key)
            && !self.idle_resume_holds_send()
            && self.staged().is_empty()
            && state.queue.is_empty()
            && !state.send_in_flight(chat_id)
            && !self.run_live(cx)
            && !self.input.read(cx).dictation.phase.active();
        free.then(|| SharedString::from(text.to_owned()))
    }

    /// Put the suggestion in the composer, to edit or send.
    pub(super) fn take_suggestion(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.offered_suggestion(cx) else {
            return;
        };
        if self.input.read(cx).takeable_suggestion() {
            self.input
                .update(cx, |input, cx| input.set_text(text.to_string(), cx));
            cx.notify();
        }
    }

    /// Escape puts this suggestion away; the next reply may bring another.
    pub(super) fn dismiss_suggestion(&mut self, cx: &mut Context<Self>) {
        let after = self
            .state
            .read(cx)
            .prompt_suggestion
            .as_ref()
            .map(|suggestion| suggestion.after.clone());
        self.dismissed_suggestion = after;
        self.sync_placeholder(cx);
        cx.notify();
    }

    /// The composer's Escape: `true` when it put a suggestion away.
    pub(super) fn suggestion_escape(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let dismisses = event.keystroke.key == "escape"
            && self.mention.token.is_none()
            && self.slash.token.is_none()
            && self.input.read(cx).takeable_suggestion();
        if dismisses {
            self.dismiss_suggestion(cx);
        }
        dismisses
    }

    /// The input, with the Tab key at its end while a suggestion shows.
    pub(super) fn render_input_with_suggestion(&self, cx: &mut Context<Self>) -> gpui::Div {
        let input = self.input.clone();
        if !input.read(cx).takeable_suggestion() {
            return div().relative().child(input);
        }
        let theme = Theme::of(cx).clone();
        div()
            .relative()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(8.0))
            .child(div().flex_1().min_w_0().child(input))
            .child(
                crate::popover::key_cap(&theme)
                    .id("use-suggested-prompt")
                    .flex_none()
                    .text_size(px(11.0))
                    .font_family(theme.font_mono.clone())
                    .text_color(theme.text_muted)
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme.text))
                    .role(gpui::Role::Button)
                    .aria_label("Use suggested prompt")
                    .child("tab")
                    // The composer keeps the keyboard.
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.prevent_default()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.take_suggestion(cx);
                    })),
            )
    }
}
