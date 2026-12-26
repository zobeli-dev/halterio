//! The sidebar's draft marker (DAN-105): an amber pencil-on-square at the
//! start of a session row whose composer was left holding unsent content.
//! It sits beside the row's status, never in its place.
//!
//! Which sessions qualify is the composer's call
//! ([`Composer::has_unsent_draft`]); this module draws the glyph and names it
//! for screen readers.

use super::*;

/// What a screen reader adds to a marked row's name.
pub(super) const UNSENT_DRAFT_A11Y: &str = "has unsent draft";

/// The element id and test selector of `row_id`'s marker.
pub(super) fn marker_id(row_id: &str) -> String {
    format!("{row_id}-unsent-draft")
}

impl Shell {
    /// Whether `chat_id`'s row wears the marker.
    pub(super) fn has_unsent_draft(&self, chat_id: &str, cx: &App) -> bool {
        self.composer.read(cx).has_unsent_draft(chat_id)
    }

    /// The marker for `row_id`, when `chat_id` has an unsent draft. The
    /// theme's warning amber, not a fixed color, so it reads in every theme.
    /// Settled rows keep it at full strength: unsent work is the one thing
    /// on them worth noticing.
    pub(super) fn unsent_draft_marker(
        &self,
        chat_id: &str,
        row_id: &str,
        theme: &Theme,
        cx: &App,
    ) -> Option<AnyElement> {
        self.has_unsent_draft(chat_id, cx).then(|| {
            let id = marker_id(row_id);
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .flex_none()
                .flex()
                .items_center()
                .child(
                    icon(icons::SESSION_DRAFT)
                        .size(px(SIDEBAR_ACTIVE_HARNESS_ICON_SIZE))
                        .text_color(theme.warning),
                )
                .into_any_element()
        })
    }

    /// Fixture seam: leave unsent text in these sessions' composers.
    pub fn fixture_unsent_drafts(&mut self, drafts: Vec<(String, String)>, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| {
            for (chat_id, text) in drafts {
                composer.fixture_leave_draft(chat_id, text, cx);
            }
        });
        cx.notify();
    }
}
