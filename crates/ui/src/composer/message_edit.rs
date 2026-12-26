//! Edit and resend (plan Q12): a sent message's text loaded back into the
//! composer. Sending it asks the chat's host to cut the chat before that
//! message (`EditChatMessage`: the turns from it on move to a kept copy),
//! then sends the new text the ordinary way. Escape restores the draft that
//! was there before.

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use halterio_proto::chat_fork::EditChatMessageResponse;
use halterio_rpc::methods;

use super::{Composer, QUEUE_COMPOSER_OVERLAP};
use crate::icons::{self, icon};
use crate::popover;
use crate::theme::Theme;

const SIDE_INSET: f32 = 16.0;
const ROW_HEIGHT: f32 = 36.0;

/// The sent message the composer is editing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MessageEdit {
    pub chat_id: String,
    pub message_id: String,
    /// The chat's host (the cut happens there).
    pub device_id: String,
    /// The draft the edit replaced, restored on cancel.
    pub saved_draft: String,
    /// Whether debug mode was armed for that draft, restored on cancel.
    pub saved_debug: bool,
    /// The cut was asked for and hasn't answered yet.
    pub sending: bool,
}

/// The strip's wording.
pub(crate) const HEADLINE: &str = "Editing a message";
pub(crate) const DETAIL: &str =
    "Sending replaces it. The reply and everything after it move to a copy.";

impl Composer {
    /// Put `text` (message `message_id` of `chat_id`) in the composer for
    /// editing. The current draft comes back on cancel.
    pub(crate) fn begin_message_edit(
        &mut self,
        chat_id: String,
        message_id: String,
        device_id: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if self.editing_queued.is_some() {
            self.show_error("Finish editing the queued message first.", cx);
            return;
        }
        let (saved_draft, saved_debug) = match &self.message_edit {
            Some(edit) => (edit.saved_draft.clone(), edit.saved_debug),
            None => (self.input.read(cx).text().to_string(), self.debug_mode()),
        };
        // A debug-mode message comes back as its own words, the switch on.
        let (text, debug) = match halterio_proto::debug_mode::unwrap(&text) {
            Some(own) => (own.to_string(), true),
            None => (text, false),
        };
        self.message_edit = Some(MessageEdit {
            chat_id,
            message_id,
            device_id,
            saved_draft,
            saved_debug,
            sending: false,
        });
        self.set_debug_mode(debug, cx);
        self.failure = None;
        self.input.update(cx, |input, cx| input.set_text(text, cx));
        self.focus_pending = true;
        cx.notify();
    }

    /// Back out of an edit, the earlier draft restored. `false` when none.
    pub(crate) fn cancel_message_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(edit) = self.message_edit.take() else {
            return false;
        };
        self.input
            .update(cx, |input, cx| input.set_text(edit.saved_draft, cx));
        self.set_debug_mode(edit.saved_debug, cx);
        cx.notify();
        true
    }

    /// Navigation away from the edited chat drops the edit (its text stays
    /// in that chat's draft).
    pub(crate) fn message_edit_follows(&mut self, selected: Option<&str>) {
        if self
            .message_edit
            .as_ref()
            .is_some_and(|edit| Some(edit.chat_id.as_str()) != selected && !edit.sending)
        {
            self.message_edit = None;
        }
    }

    /// Submit with an edit open: cut the chat, then send `text`. `true` when
    /// the edit took the submit.
    pub(crate) fn commit_message_edit(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        let Some(edit) = self.message_edit.as_mut() else {
            return false;
        };
        if edit.sending {
            return true;
        }
        if text.trim().is_empty() {
            self.show_error(
                "Type the new message, or press Esc to keep the old one.",
                cx,
            );
            return true;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_error(message, cx);
            return true;
        };
        edit.sending = true;
        let params = serde_json::json!({
            "chatId": edit.chat_id,
            "messageId": edit.message_id,
            "keptChatId": uuid::Uuid::new_v4().to_string(),
            "targetDeviceId": edit.device_id,
        });
        let chat_id = edit.chat_id.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<EditChatMessageResponse>(methods::EDIT_CHAT_MESSAGE, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.message_edit = None;
                        // Still on the chat: send as usual. Elsewhere, the
                        // text waits in the composer when the user is back.
                        if this.state.read(cx).selected_chat.as_deref() == Some(chat_id.as_str()) {
                            this.note_typed_prompt(&text, cx);
                            this.send(text, false, cx);
                        }
                    }
                    Err(error) => {
                        if let Some(edit) = this.message_edit.as_mut() {
                            edit.sending = false;
                        }
                        this.show_error(crate::user_error::describe("edit the message", &error), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// The "Editing a message" strip over the composer.
    pub(crate) fn render_message_edit_strip(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let edit = self.message_edit.as_ref()?;
        if self.state.read(cx).selected_chat.as_deref() != Some(edit.chat_id.as_str()) {
            return None;
        }
        let theme = Theme::of(cx).clone();
        let accent = theme.accent;
        let cancel = popover::btn_ghost(&theme, "Cancel", "message-edit-cancel")
            .id("message-edit-cancel")
            .debug_selector(|| "message-edit-cancel".into())
            .role(gpui::Role::Button)
            .tab_index(0)
            .focus_visible(move |style| style.bg(accent.opacity(0.14)))
            .flex_none()
            .py(px(4.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.cancel_message_edit(cx);
            }));
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_baseline()
            .gap(px(8.0))
            .text_size(crate::typography::ui_rems(13.0))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(HEADLINE),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_muted)
                    .child(SharedString::from(if edit.sending {
                        "Moving the later turns to a copy…"
                    } else {
                        DETAIL
                    })),
            );
        let row = div()
            .debug_selector(|| "message-edit-strip".into())
            .min_h(px(ROW_HEIGHT))
            .pl(px(8.0))
            .pr(px(2.0))
            .mb(px(4.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                icon(icons::PEN)
                    .flex_none()
                    .size(px(14.0))
                    .text_color(theme.text_muted),
            )
            .child(text)
            .child(cancel);
        let surface = crate::queue::queue_panel_surface(&theme, cx.has_active_drag()).child(row);
        Some(
            div()
                .mx(px(SIDE_INSET))
                .mb(px(-(Theme::SPACE_SM + QUEUE_COMPOSER_OVERLAP)))
                .child(crate::frost::frosted(
                    crate::queue::PANEL_RADIUS,
                    crate::frost::MENU_BLUR,
                    surface,
                ))
                .into_any_element(),
        )
    }
}
