//! A template's starters (H18, docs/design/hive.md §4): once a bug made from
//! one of Halterio's templates has said its first words, up to two first
//! jobs as buttons under that reply. A click sends the line as the person's
//! ordinary message; once the person has sent anything they are gone.
//!
//! Drawn as the end of the transcript's last row (`transcript.rs`), so they
//! scroll with the reply and never cover it.

use super::*;
use crate::transcript::{Transcript, TranscriptEvent};
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};

fn is_kickoff(entry: &SessionMessageEntry) -> bool {
    entry.parts.iter().any(|part| {
        matches!(part, MessagePart::Text { text, .. }
            if halterio_proto::hive::is_kickoff(text))
    })
}

/// Whether `transcript` is a new bug's first words and nothing since: the
/// kickoff Halterio sent, then its whole reply, and not a word of anyone
/// else's.
fn only_introduced(transcript: &[SessionMessageEntry]) -> bool {
    let mut sent = transcript
        .iter()
        .filter(|entry| entry.role == MessageRole::User);
    if !sent.next().is_some_and(is_kickoff) || sent.next().is_some() {
        return false;
    }
    transcript.last().is_some_and(|last| {
        last.role == MessageRole::Assistant
            && matches!(last.status, None | Some(MessageStatus::Complete))
    }) && transcript
        .iter()
        .filter(|entry| entry.role == MessageRole::Assistant)
        .flat_map(|entry| &entry.parts)
        .any(|part| matches!(part, MessagePart::Text { text, .. } if !text.trim().is_empty()))
}

/// The starters the open session `chat_id` offers now: none but for a bug's
/// own session, made from one of Halterio's templates, idle after its first
/// reply, that the person hasn't written to.
pub(crate) fn starters_for(state: &AppState, chat_id: &str) -> &'static [&'static str] {
    let offer = || {
        if state.selected_chat.as_deref() != Some(chat_id)
            || !state.queue.is_empty()
            || !state.pending_echoes().is_empty()
        {
            return None;
        }
        // Its other conversations (H13) have no row of their own here.
        let bug = halterio_proto::hive::bug(&state.sidebar_preferences.hive, chat_id)?;
        let template = halterio_proto::hive::templates::find(bug.template.as_deref()?)?;
        let chat = state.chats.iter().find(|chat| chat.id == chat_id)?;
        let idle = matches!(
            state.display_status_for(chat, Utc::now()),
            ChatIndicator::Idle | ChatIndicator::Completed
        );
        (idle && only_introduced(&state.transcript)).then_some(template.starters)
    };
    offer().unwrap_or_default()
}

/// The buttons, for the end of the transcript's last row.
pub(crate) fn render_bug_starters(
    starters: &'static [&'static str],
    chat_id: &str,
    theme: &Theme,
    cx: &mut Context<Transcript>,
) -> Option<AnyElement> {
    if starters.is_empty() {
        return None;
    }
    let buttons = starters.iter().enumerate().map(|(ix, text)| {
        let chat_id = chat_id.to_owned();
        popover::keyboard_button(div(), theme)
            .id(("bug-starter", ix))
            .debug_selector(move || format!("bug-starter-{ix}"))
            .aria_label(format!("Send: {text}"))
            .max_w_full()
            .px(px(12.0))
            .py(px(7.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(crate::theme::hairline(0.12))
            .bg(crate::theme::ink(0.03))
            .hover(|el| el.bg(crate::theme::ink(0.08)))
            .cursor_pointer()
            .text_size(crate::typography::ui_rems(13.0))
            .line_height(px(18.0))
            .text_color(theme.text)
            .child(*text)
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(TranscriptEvent::SendStarter {
                    chat_id: chat_id.clone(),
                    text,
                });
            }))
    });
    Some(
        div()
            .id("bug-starters")
            .debug_selector(|| "bug-starters".into())
            .role(gpui::Role::Group)
            .aria_label("Ways to start")
            .mt(px(16.0))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child("You could start with"),
            )
            .children(buttons)
            .into_any_element(),
    )
}

impl Shell {
    /// A starter was clicked: the person's message, by the composer's own
    /// send. Clicked twice, the second finds none left.
    pub(in crate::shell) fn send_bug_starter(
        &mut self,
        chat_id: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if !starters_for(self.state.read(cx), chat_id).contains(&text) {
            return;
        }
        if self.state.read(cx).engine().is_none() {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        }
        self.composer
            .update(cx, |composer, cx| composer.send_starter(text, cx));
    }
}
