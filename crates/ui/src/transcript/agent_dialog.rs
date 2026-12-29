//! A dialog the agent asks with (docs/design/agent-dialogs.md), as a card in
//! the chat: who asks, the title, where it stands, and the button that opens
//! it. The dialog itself is `crate::agent_dialog`; the card never grows, so a
//! long one doesn't push the conversation away.

use std::sync::Arc;

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use halterio_proto::dialogs::Dialog;

use super::{Transcript, TranscriptEvent};
use crate::agent_dialog::{AskedDialog, Asker, Standing, standing};
use crate::settings::widgets;
use crate::theme::Theme;

/// One `dialog` part, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct DialogCard {
    pub id: SharedString,
    pub dialog: Arc<Dialog>,
}

impl Transcript {
    pub(crate) fn app_state(&self) -> &gpui::Entity<crate::state::AppState> {
        &self.state
    }

    pub(super) fn render_agent_dialog(
        &self,
        card: &DialogCard,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chat_id = self.chat_id.clone().unwrap_or_default();
        let (asker, standing) = {
            let state = self.state.read(cx);
            (
                Asker::of(state, &chat_id),
                standing(state, &chat_id, &card.id),
            )
        };
        let open = standing == Standing::Open;
        let id = format!("dialog-card-{}", card.id);
        let label = if open { "Answer" } else { "View" };
        let title = SharedString::from(card.dialog.title.clone());
        let asked = AskedDialog {
            chat_id,
            dialog_id: card.id.to_string(),
            dialog: card.dialog.clone(),
        };
        let tone = if open {
            widgets::ActionTone::Filled
        } else {
            widgets::ActionTone::Quiet
        };
        let button = widgets::action_button(theme, tone)
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!("{label} “{title}”")))
            .flex_none()
            .on_click(cx.listener(move |_, _: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                cx.emit(TranscriptEvent::OpenDialog {
                    asked: asked.clone(),
                });
            }))
            .child(label);
        let status = standing
            .ended_line(asker.name())
            .unwrap_or_else(|| "Waiting for your answer".into());
        div()
            .py(px(6.0))
            .w_full()
            .min_w_0()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .rounded(px(10.0))
                    .border_1()
                    .map(|el| {
                        if open {
                            el.border_color(theme.accent.opacity(0.22))
                                .bg(theme.accent.opacity(0.06))
                        } else {
                            el.border_color(crate::theme::hairline(0.08))
                                .bg(crate::theme::ink(0.02))
                        }
                    })
                    .px(px(12.0))
                    .py(px(10.0))
                    .children(asker.face.map(|face| face.plate(36.0, 3.0, None)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_size(crate::typography::ui_rems(12.0))
                                    .text_color(theme.text_muted)
                                    .truncate()
                                    .child(format!("{} asks", asker.name())),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(crate::typography::ui_rems(14.0))
                                    .text_color(theme.text)
                                    .truncate()
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(crate::typography::ui_rems(12.5))
                                    .text_color(theme.text_muted)
                                    .truncate()
                                    .child(status),
                            ),
                    )
                    .child(button),
            )
            .into_any_element()
    }
}
