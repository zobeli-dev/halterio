//! Sessions left with unsent composer content (DAN-105), for the sidebar's
//! draft marker.
//!
//! The composer already keeps what you typed per chat key (`drafts`,
//! `attachments`) and swaps it on navigation. This module only
//! answers "which sessions that aren't open hold something unsent", and tells
//! the shell when that answer changes. Typing in the open session never
//! changes it: the open session is left out until you leave it, so the
//! sidebar repaints on a switch, a hand-back or a background staging, not on
//! a keystroke.
//!
//! Not the ⌘S saved drafts (`drafts.rs`, `drafts_tray.rs`, `draft_store.rs`):
//! those are parked on disk and leave the composer empty.

use std::collections::HashSet;

use gpui::Context;

use super::{Composer, ComposerEvent};

/// Whether a chat key's stored content counts as unsent work: text with
/// something besides whitespace, or any staged file.
pub(super) fn is_unsent(text: Option<&str>, attachments: usize) -> bool {
    text.is_some_and(|text| !text.trim().is_empty()) || attachments > 0
}

/// The marked set, kept on the composer so the sidebar reads it per row with
/// one hash lookup.
#[derive(Default)]
pub(crate) struct UnsentDrafts {
    chats: HashSet<String>,
}

impl Composer {
    /// Whether `chat_id`'s sidebar row wears the draft marker: the session
    /// is not the open one and its composer holds unsent content.
    pub(crate) fn has_unsent_draft(&self, chat_id: &str) -> bool {
        self.unsent_drafts.chats.contains(chat_id)
    }

    /// IM23: whether this composer holds anything unsent in any session (the
    /// open one's text included), or a send, with its uploads, is still
    /// going. Restart to update when idle waits for it.
    pub(crate) fn holds_unsent_work(&self, cx: &gpui::App) -> bool {
        !self.input.read(cx).text().trim().is_empty()
            || self
                .drafts
                .iter()
                .any(|(key, text)| *key != self.current_key && !text.trim().is_empty())
            || self.attachments.values().any(|staged| !staged.is_empty())
            || self.sending.values().any(|count| *count > 0)
            // Compact & send's queued message (DAN-112).
            || self.idle_resume.held.is_some()
    }

    /// Whether `key` would be marked, from what the composer has stored.
    /// The open session and the new-session canvas ("") never are.
    fn unsent_draft_at(&self, key: &str) -> bool {
        !key.is_empty()
            && key != self.current_key
            && is_unsent(
                self.drafts.get(key).map(String::as_str),
                self.attachments.get(key).map_or(0, Vec::len),
            )
    }

    /// Bring the marked set up to date and tell the shell when it changed.
    /// Cheap enough to run on every state change: it walks the stored keys
    /// and allocates only when the set differs.
    pub(super) fn sync_unsent_drafts(&mut self, cx: &mut Context<Self>) {
        let stale = self
            .unsent_drafts
            .chats
            .iter()
            .any(|key| !self.unsent_draft_at(key));
        let missing = || {
            self.drafts
                .keys()
                .chain(self.attachments.keys())
                .any(|key| !self.unsent_drafts.chats.contains(key) && self.unsent_draft_at(key))
        };
        if !stale && !missing() {
            return;
        }
        let chats = self
            .drafts
            .keys()
            .chain(self.attachments.keys())
            .filter(|key| self.unsent_draft_at(key))
            .cloned()
            .collect();
        self.unsent_drafts.chats = chats;
        cx.emit(ComposerEvent::UnsentDraftsChanged);
    }

    /// Fixture seam: leave `text` in `chat_id`'s composer as if typed there
    /// and navigated away from.
    pub(crate) fn fixture_leave_draft(
        &mut self,
        chat_id: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.drafts.insert(chat_id, text);
        self.sync_unsent_drafts(cx);
    }
}

#[cfg(test)]
impl Composer {
    /// Press send, as the Return key does.
    pub(crate) fn submit_for_test(&mut self, cx: &mut Context<Self>) {
        self.on_submit(cx);
    }

    /// A background file read finishing for `key`.
    pub(crate) fn adopt_staged_for_test(
        &mut self,
        key: String,
        staged: Vec<crate::attachments::StagedAttachment>,
        cx: &mut Context<Self>,
    ) {
        self.adopt_staged_attachments(key, staged, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::is_unsent;

    #[test]
    fn whitespace_alone_is_not_a_draft() {
        assert!(!is_unsent(None, 0));
        assert!(!is_unsent(Some(""), 0));
        assert!(!is_unsent(Some(" \n\t "), 0));
        assert!(is_unsent(Some("  half a thought"), 0));
    }

    #[test]
    fn staged_files_alone_are_a_draft() {
        assert!(is_unsent(None, 1));
        assert!(is_unsent(Some("  "), 1));
    }
}
