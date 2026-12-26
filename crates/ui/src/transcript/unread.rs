//! The transcript's side of the NEW divider (IM15, [`crate::new_divider`]):
//! resolve it once from the first full transcript after the session was
//! selected, then open at its target row. Only the primary transcript does
//! this; side-chat and subagent panes open as before.

use super::*;
use crate::new_divider::{self, TranscriptDivider};

impl Transcript {
    /// Forget the divider of the session this instance showed before.
    pub(super) fn reset_new_divider(&mut self) {
        self.new_divider = TranscriptDivider::default();
    }

    /// Resolve the divider once the selected session's full transcript is
    /// in. A session selected without unseen activity resolves to none with
    /// its replay, so entries that arrive while it's open never get one.
    pub(super) fn resolve_new_divider(&mut self, replay: TranscriptReplayState, cx: &gpui::App) {
        if self.new_divider.resolved {
            return;
        }
        if self.doc_override.is_some() {
            self.new_divider.resolved = true;
            return;
        }
        let state = self.state.read(cx);
        let marker = state
            .unread_marker
            .as_ref()
            .filter(|marker| self.chat_id.as_deref() == Some(marker.chat_id.as_str()));
        let Some(marker) = marker else {
            // No unseen activity when it was selected. Decide once the
            // replay is in; from then on, nothing that arrives gets one.
            if replay != TranscriptReplayState::Pending {
                self.new_divider.resolved = true;
            }
            return;
        };
        // A cached copy shown while the opening reset is on its way can be
        // older than what's new: wait for a reset after the selection.
        if replay == TranscriptReplayState::Pending || state.transcript_resets == marker.resets_at {
            return;
        }
        self.new_divider.divider = new_divider::resolve(&state.transcript, marker.since_ms);
        self.new_divider.resolved = true;
    }

    /// Open at the divider's target once its rows exist: the final answer
    /// of one finished turn, or the divider. The list clamps a target whose
    /// rows don't fill the view, so a short new part still opens at the
    /// bottom. True when it scrolled.
    pub(super) fn place_new_divider(&mut self) -> bool {
        if self.new_divider.placed || self.own_turn.is_some() {
            return false;
        }
        let Some(divider) = &self.new_divider.divider else {
            return false;
        };
        let Some(ix) = new_divider::target_row(&self.rows, divider) else {
            return false;
        };
        let top_gap = if ix == 0 {
            Theme::TITLEBAR_HEIGHT + Theme::SPACE_LG + 10.0
        } else {
            top_gap_for(self.rows.get(ix - 1), &self.rows[ix])
        };
        // Leave the row's own top (the divider, when it's the target) just
        // under the titlebar the transcript scrolls beneath.
        let offset = top_gap - (Theme::TITLEBAR_HEIGHT + Theme::SPACE_MD);
        // The new part wins over a remembered scroll position.
        self.pending_viewport = None;
        self.pinned = false;
        self.list.scroll_to(ListOffset {
            item_ix: ix,
            offset_in_item: px(offset),
        });
        self.new_divider.placed = true;
        self.new_divider.landing = true;
        self.viewport_finalize_pending = true;
        true
    }

    /// After the opening scroll's first layout: a target the list clamped to
    /// the bottom (everything new fits) follows the tail again, as opening
    /// there always did.
    pub(super) fn settle_new_divider_landing(&mut self, distance: f32) {
        if std::mem::take(&mut self.new_divider.landing) && distance <= 1.0 {
            self.pinned = true;
        }
    }

    /// The divider above row `ix`, when it goes there.
    pub(super) fn new_divider_above(&self, ix: usize, theme: &Theme) -> Option<AnyElement> {
        self.new_divider
            .is_above(&self.rows, ix)
            .then(|| new_divider::divider(theme))
    }

    /// The entry the divider sits above, for tests and fixtures.
    pub fn new_divider_entry(&self) -> Option<SharedString> {
        self.new_divider
            .divider
            .as_ref()
            .map(|divider| divider.entry_id.clone())
    }
}

impl Transcript {
    /// The entry of the row at the top of the view, for fixtures that check
    /// where a session opened.
    pub fn fixture_top_entry(&self) -> Option<SharedString> {
        let top = self.list.logical_scroll_top();
        self.rows.get(top.item_ix).map(|row| row.entry_id.clone())
    }
}
