//! H16: handing something to a bug from any session (docs/design/hive.md §4).
//! `@<bug>` in a composer sends the message to the bug's queue
//! (`crate::composer::hive_mention`); here the shell says it went and, when
//! the session could join that bug's crew, offers to move it there. Nothing
//! moves without that click, and the engine still decides (`adoptIntoCrew`).
//!
//! The transcript's selection menu has "Hand to a bug…" too: the bug opens
//! with the quote in its composer, and nothing is sent.

use super::*;
use crate::composer::hive_mention;

/// What the shell says after a hand-off: the toast's text, and the crew move
/// it offers as `(session, bug, button label)`.
#[derive(Debug, PartialEq)]
pub(super) struct Handed {
    pub message: String,
    pub offer: Option<(String, String, String)>,
}

impl Shell {
    /// The toast for a message `from_chat_id` handed to `bug_id`.
    pub(super) fn handed(
        &self,
        bug_id: &str,
        bug_name: &str,
        from_chat_id: Option<&str>,
        cx: &App,
    ) -> Handed {
        let offer = from_chat_id
            .filter(|from| {
                self.crew_choices(from, cx)
                    .iter()
                    .any(|choice| choice.chat_id == bug_id)
            })
            .map(|from| {
                (
                    from.to_owned(),
                    bug_id.to_owned(),
                    hive_mention::move_label(bug_name),
                )
            });
        Handed {
            message: hive_mention::sent(bug_name),
            offer,
        }
    }

    pub(in crate::shell) fn on_handed_to_bug(
        &mut self,
        event: &ComposerEvent,
        cx: &mut Context<Self>,
    ) {
        let ComposerEvent::HandedToBug {
            bug_id,
            bug_name,
            from_chat_id,
        } = event
        else {
            return;
        };
        let handed = self.handed(bug_id, bug_name, from_chat_id.as_deref(), cx);
        match handed.offer {
            Some((from, bug, label)) => {
                let shell = cx.weak_entity();
                crate::toast::show_with_action(
                    cx,
                    crate::toast::ToastKind::Success,
                    handed.message,
                    label,
                    move |_, cx| {
                        let (from, bug) = (from.clone(), bug.clone());
                        shell
                            .update(cx, |shell, cx| shell.adopt_into_crew(from, bug, cx))
                            .ok();
                    },
                );
            }
            None => crate::toast::show(cx, crate::toast::ToastKind::Success, handed.message),
        }
    }

    /// The selection menu's "Hand to a bug…": open the bug with the quote in
    /// its composer, saying where it came from. Nothing is sent.
    pub(in crate::shell) fn quote_to_bug(
        &mut self,
        chat_id: Option<&str>,
        text: &str,
        bug_id: &str,
        cx: &mut Context<Self>,
    ) {
        let comment = chat_id.map(|id| {
            let state = self.state.read(cx);
            let title = state
                .chats
                .iter()
                .find(|chat| chat.id == id)
                .and_then(|chat| chat.title.as_deref())
                .map(crate::transcript::single_line)
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| "Untitled session".into());
            quote_comment(&title, id)
        });
        self.open_bug(bug_id.to_owned(), cx);
        // The bug's draft: the composer loads it when it follows the
        // selection there, or takes it at once if it already has.
        self.composer.update(cx, |composer, cx| {
            composer.add_quote_for(bug_id, text, comment.as_deref().unwrap_or_default(), cx)
        });
        cx.notify();
    }
}

/// The comment on a quote handed to a bug: where it came from.
pub(super) fn quote_comment(title: &str, chat_id: &str) -> String {
    format!("From \u{201c}{title}\u{201d}, chat {chat_id}")
}

impl Shell {
    /// Fixture hook: `typed` in the open session's composer, caret at the
    /// end, so its `@` list opens.
    pub fn fixture_hive_mention(&mut self, typed: &str, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text(typed, cx));
            cx.notify();
        });
    }

    /// Fixture hook: the toast after a message `from` handed to `bug`.
    pub fn fixture_handed_to_bug(
        &mut self,
        bug: String,
        from: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let name = {
            let state = self.state.read(cx);
            state
                .chats
                .iter()
                .find(|chat| chat.id == bug)
                .map(bug_name)
                .unwrap_or_default()
        };
        self.on_handed_to_bug(
            &ComposerEvent::HandedToBug {
                bug_id: bug,
                bug_name: name,
                from_chat_id: from,
            },
            cx,
        );
    }
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
