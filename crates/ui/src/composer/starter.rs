//! A starter's send (H18, `shell/hive/starters.rs`): a line a new bug's
//! template offers, sent as the person's ordinary message in the open
//! session. What they had in the composer, words, files, comments and debug
//! mode, isn't part of it and stays there.

use super::*;

impl Composer {
    /// Send `text` in the open session. False when the composer couldn't
    /// have sent now either; it says why where it would have.
    pub(crate) fn send_starter(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.state.read(cx).selected_chat.is_none()
            || self.state.read(cx).engine().is_none()
            || self.run_live(cx)
            || self.send_blocked(cx)
            || self.hold_for_cloud(false, cx)
        {
            return false;
        }
        let key = self.current_key.clone();
        let typed = self.input.read(cx).text().to_string();
        let files = self.attachments.remove(&key);
        let chips = self.attachment_drafts.remove(&key);
        let comments = self
            .state
            .update(cx, |state, _| state.take_review_comments(&key));
        let debug = self.debug_mode.remove(&key);
        self.send(text.to_owned(), false, cx);
        self.restore_debug_mode(&key, debug);
        if let Some(files) = files {
            self.attachments.insert(key.clone(), files);
        }
        if let Some(chips) = chips {
            self.attachment_drafts.insert(key.clone(), chips);
        }
        self.state.update(cx, |state, _| {
            for comment in comments {
                state.add_review_comment(&key, comment);
            }
        });
        if !typed.is_empty() {
            self.input.update(cx, |input, cx| input.set_text(typed, cx));
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
impl Composer {
    pub(crate) fn set_starter_test_draft(&mut self, text: &str, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_text(text.to_owned(), cx));
    }

    pub(crate) fn starter_test_draft(&self, cx: &App) -> String {
        self.input.read(cx).text().to_string()
    }
}
