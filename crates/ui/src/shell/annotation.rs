//! Annotate's "Add to chat": the keyframes and narration land in the current
//! session's composer (docs/design/annotate.md).
use super::*;

impl Shell {
    /// Opens the selected session (or the new-session canvas) and adds the
    /// annotation to its draft.
    pub(crate) fn receive_annotation(
        &mut self,
        frames: Vec<std::path::PathBuf>,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.state.read(cx).selected_chat.clone() {
            Some(chat_id) => self.open_chat(chat_id, cx),
            None => self.set_route(Route::Chat, cx),
        }
        self.composer.update(cx, |composer, cx| {
            composer.add_annotation(frames, prompt, cx)
        });
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }
}
