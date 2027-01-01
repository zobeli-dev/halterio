//! The question, options and preview share a scrollable area above the answer.
use gpui::{AnyElement, Context, ScrollHandle, Window, div, prelude::*, px};

use super::Composer;
use crate::{edge_fade, popover, theme::Theme};

pub(super) struct QuestionScroll {
    pub(super) body: ScrollHandle,
    bar: popover::MenuScrollbarState,
}

impl Default for QuestionScroll {
    fn default() -> Self {
        Self {
            body: ScrollHandle::new(),
            bar: popover::MenuScrollbarState::kept(),
        }
    }
}

impl QuestionScroll {
    /// Keep a line in common between pages of a long plan.
    pub(super) fn page(&self, key: &str) -> bool {
        if !matches!(key, "pageup" | "pagedown") || self.body.max_offset().y <= px(0.0) {
            return false;
        }
        let step = (self.body.bounds().size.height - px(24.0)).max(px(24.0));
        let mut offset = self.body.offset();
        offset.y += if key == "pageup" { step } else { -step };
        self.body.set_offset(offset);
        true
    }
}

impl Composer {
    pub(super) fn question_body(
        &mut self,
        content: impl IntoElement,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rail = popover::rail_for(
            self,
            popover::RailAccess {
                bar: |this| &mut this.wizard_scroll.bar,
                scroll: |this| this.wizard_scroll.body.clone(),
            },
            "wizard-scrollbar",
            theme,
            cx,
        );
        // The rail uses the previous layout, including when a pick changed the preview.
        let scroll = &self.wizard_scroll.body;
        let drawn = (scroll.max_offset(), scroll.bounds().size);
        cx.on_next_frame(window, move |this, _, cx| {
            let scroll = &this.wizard_scroll.body;
            if (scroll.max_offset(), scroll.bounds().size) != drawn {
                cx.notify();
            }
        });
        let body = div()
            .id("wizard-body")
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .child(content);
        div()
            .relative()
            // Inset the thumb and the text together, below the rounded corner.
            .mt(px(16.0))
            .flex()
            .flex_col()
            .min_h_0()
            .child(edge_fade::edge_faded(16.0, true, true, body).fade_overflow_y(scroll))
            .children(rail)
            .into_any_element()
    }
}
