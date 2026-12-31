//! The fork seam in a transcript (plan Q12): a labeled divider between the
//! copied history and the chat's own turns, saying where the chat came from
//! and, when its harness couldn't fork its own session there, that it
//! started a new session with a summary. The wording is pure, so it is
//! tested without a window.

use gpui::{AnyElement, ClickEvent, SharedString, Window, div, prelude::*, px};
use halterio_doc::{ForkKind, ForkResume, ForkSeam};
use halterio_proto::HarnessId;

use crate::theme::Theme;

/// What the divider says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MarkerCopy {
    /// Over the rule: "Forked from", "Edited", ….
    pub caption: &'static str,
    /// Under it, the other chat: its title, or a sentence naming it.
    pub title: String,
    /// The line about the harness session, when it isn't the native one.
    pub note: Option<String>,
}

fn harness_name(slug: Option<&str>) -> &'static str {
    match slug.and_then(HarnessId::from_slug) {
        Some(HarnessId::ClaudeCode) => "Claude Code",
        Some(HarnessId::Codex) => "Codex",
        Some(HarnessId::Cursor) => "Cursor",
        Some(HarnessId::Devin) => "Devin",
        Some(HarnessId::Grok) => "Grok",
        Some(HarnessId::Hermes) => "Hermes",
        Some(HarnessId::Pi) => "Pi",
        Some(HarnessId::Opencode) => "opencode",
        Some(HarnessId::Antigravity) => "Antigravity",
        Some(HarnessId::Copilot) => "Copilot",
        Some(HarnessId::OhMyPi) => "oh-my-pi",
        Some(HarnessId::Mock) | None => "This agent",
    }
}

/// The divider's wording for a seam whose other chat is titled
/// `source_title`. `None` seams are side chats cut at the latest reply.
pub(crate) fn copy(source_title: &str, seam: Option<&ForkSeam>) -> MarkerCopy {
    let Some(seam) = seam else {
        return MarkerCopy {
            caption: "Forked from",
            title: source_title.to_owned(),
            note: None,
        };
    };
    let (caption, title) = match seam.kind {
        ForkKind::Edited => (
            "Edited",
            format!("The earlier version continues in “{source_title}”"),
        ),
        ForkKind::Kept => ("Kept before an edit", source_title.to_owned()),
        ForkKind::Moved => ("Handed off", source_title.to_owned()),
        ForkKind::At | ForkKind::Unknown => ("Forked from", source_title.to_owned()),
    };
    let note = (seam.resume == ForkResume::Summary).then(|| {
        let name = harness_name(seam.harness.as_deref());
        if seam.kind == ForkKind::Moved {
            return format!(
                "{name} went on there with a summary of everything above."
            );
        }
        format!(
            "{name} can’t resume a conversation mid-history, so this started a new session with a summary of everything above."
        )
    });
    MarkerCopy {
        caption,
        title,
        note,
    }
}

type OpenHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static>;

/// The divider. `open` makes the other chat's line a link to it.
pub(crate) fn fork_marker(
    row_id: SharedString,
    source_title: SharedString,
    seam: Option<&ForkSeam>,
    open: Option<OpenHandler>,
    theme: &Theme,
) -> AnyElement {
    let copy = copy(&source_title, seam);
    let rule = || div().flex_1().min_w_0().h(px(1.0)).bg(theme.border_strong);
    let title = div()
        .id(SharedString::from(format!("fork-marker-open-{row_id}")))
        .max_w_full()
        .min_w_0()
        .truncate()
        .text_size(crate::typography::ui_rems(13.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .child(SharedString::from(copy.title));
    let title = match open {
        Some(open) => title
            .cursor_pointer()
            .hover(|style| style.text_color(theme.text))
            .on_click(open)
            .tooltip(crate::settings::widgets::text_tooltip("Open that session"))
            .into_any_element(),
        None => title.into_any_element(),
    };
    div()
        .py(px(14.0))
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(rule())
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_faint)
                        .child(copy.caption),
                )
                .child(rule()),
        )
        .child(title)
        .children(copy.note.map(|note| {
            div()
                .max_w(px(520.0))
                .text_center()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted.opacity(0.8))
                .child(SharedString::from(note))
        }))
        .into_any_element()
}

/// The Q12 actions in a user message's hover strip, after Copy: Edit and
/// resend, Fork from here, Fork into a new worktree.
pub(crate) fn message_actions(
    chat_id: &str,
    message_id: &SharedString,
    edit_text: &SharedString,
    theme: &Theme,
    cx: &mut gpui::Context<crate::transcript::Transcript>,
) -> AnyElement {
    use crate::transcript::TranscriptEvent;
    let button = |key: &str, glyph: &'static str, tooltip: &'static str| {
        let fade_key = format!("{key}-hover-{message_id}");
        div()
            .id(SharedString::from(format!("{key}-{message_id}")))
            .debug_selector({
                let selector = format!("{key}-{message_id}");
                move || selector.clone()
            })
            .size(px(Theme::SPACE_MD * 2.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(Theme::CONTROL_RADIUS))
            .cursor_pointer()
            .bg(crate::motion::hover_blend(
                &fade_key,
                gpui::transparent_black(),
                crate::theme::ink(0.08),
            ))
            .on_hover(crate::motion::hover_listener(fade_key))
            .tooltip(crate::settings::widgets::text_tooltip(tooltip))
            .child(
                crate::icons::icon(glyph)
                    .size(px(14.0))
                    .text_color(theme.text_muted),
            )
    };
    let (chat, message, text) = (
        chat_id.to_owned(),
        message_id.to_string(),
        edit_text.to_string(),
    );
    let edit =
        button("edit-message", crate::icons::PEN, "Edit and resend").on_click(cx.listener({
            let (chat, message) = (chat.clone(), message.clone());
            move |_, _: &ClickEvent, _, cx| {
                cx.emit(TranscriptEvent::EditMessage {
                    chat_id: chat.clone(),
                    message_id: message.clone(),
                    text: text.clone(),
                });
            }
        }));
    let fork = |worktree: bool| {
        let (chat, message) = (chat.clone(), message.clone());
        move |_: &mut crate::transcript::Transcript,
              _: &ClickEvent,
              _: &mut Window,
              cx: &mut gpui::Context<crate::transcript::Transcript>| {
            cx.emit(TranscriptEvent::ForkFromMessage {
                chat_id: chat.clone(),
                message_id: message.clone(),
                worktree,
            });
        }
    };
    let fork_here = button("fork-message", crate::icons::FORK, "Fork from here")
        .on_click(cx.listener(fork(false)));
    let fork_worktree = button(
        "fork-message-worktree",
        crate::icons::GIT_BRANCH,
        "Fork into a new worktree",
    )
    .on_click(cx.listener(fork(true)));
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .child(edit)
        .child(fork_here)
        .child(fork_worktree)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seam(kind: ForkKind, resume: ForkResume) -> ForkSeam {
        ForkSeam {
            kind,
            message_id: Some("u2".into()),
            resume,
            harness: Some("cursor".into()),
            note: None,
        }
    }

    #[test]
    fn side_chats_and_native_forks_say_where_they_came_from() {
        let old = copy("Main", None);
        assert_eq!(
            (old.caption, old.title.as_str(), old.note),
            ("Forked from", "Main", None)
        );
        let native = copy("Main", Some(&seam(ForkKind::At, ForkResume::Native)));
        assert_eq!(native.caption, "Forked from");
        assert_eq!(native.note, None);
    }

    #[test]
    fn a_summary_fork_says_the_harness_started_over() {
        let fork = copy("Main", Some(&seam(ForkKind::At, ForkResume::Summary)));
        assert_eq!(
            fork.note.as_deref(),
            Some(
                "Cursor can’t resume a conversation mid-history, so this started a new session with a summary of everything above."
            )
        );
    }

    #[test]
    fn an_edit_points_at_the_kept_copy_and_back() {
        let edited = copy(
            "Main (before edit)",
            Some(&seam(ForkKind::Edited, ForkResume::Native)),
        );
        assert_eq!(edited.caption, "Edited");
        assert_eq!(
            edited.title,
            "The earlier version continues in “Main (before edit)”"
        );
        let kept = copy("Main", Some(&seam(ForkKind::Kept, ForkResume::Native)));
        assert_eq!(
            (kept.caption, kept.title.as_str()),
            ("Kept before an edit", "Main")
        );
        let empty = copy("Main", Some(&seam(ForkKind::Edited, ForkResume::Empty)));
        assert_eq!(empty.note, None);
    }
}
