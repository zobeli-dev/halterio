//! The composer's resting placeholder (docs/design/halterio-identity.md §8):
//! "Describe a task for your agent…" on the new-session canvas, "Reply to
//! {agent}…" in a session, "Message {bug}…" in a session of the Hive (H19,
//! docs/design/hive.md §4). A question panel borrows the input with its own
//! placeholder and keeps it until the panel goes.

use gpui::{Context, SharedString};

use super::Composer;

/// The new-session placeholder.
pub(crate) const NEW_SESSION: &str = "Describe a task for your agent…";
/// A session whose agent has no name we know.
pub(crate) const REPLY_UNNAMED: &str = "Reply to your agent…";

/// A bug's name past this many characters is cut, so the line stays short.
const BUG_NAME_CHARS: usize = 32;

/// The placeholder in a session that is a bug, or one of its conversations.
pub(crate) fn message_bug(name: &str) -> Option<SharedString> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if name.chars().count() <= BUG_NAME_CHARS {
        return Some(format!("Message {name}…").into());
    }
    // Its own "…" says the name goes on; one is enough.
    let cut: String = name.chars().take(BUG_NAME_CHARS).collect();
    Some(format!("Message {}…", cut.trim_end()).into())
}

/// The placeholder for a composer on the new-session canvas (`new_session`)
/// or in a session run by `agent` (its display name, when known).
pub(crate) fn resting_placeholder(new_session: bool, agent: Option<&str>) -> SharedString {
    match (
        new_session,
        agent.map(str::trim).filter(|name| !name.is_empty()),
    ) {
        (true, _) => NEW_SESSION.into(),
        (false, Some(name)) => format!("Reply to {name}…").into(),
        (false, None) => REPLY_UNNAMED.into(),
    }
}

impl Composer {
    /// The placeholder this composer rests on now.
    pub(super) fn resting_placeholder(&self, cx: &gpui::App) -> SharedString {
        let state = self.state.read(cx);
        // A side chat's draft has a row before anything is sent; it is
        // still a new task.
        let new_session = state.selected_chat.is_none() || state.side_chat_unsaved();
        if !new_session
            && let Some(line) = state
                .selected_chat
                .as_deref()
                .and_then(|chat_id| crate::shell::hive_speaker(state, chat_id))
                .and_then(|bug| message_bug(&bug.name))
        {
            return line;
        }
        let pickers = self.pickers.read(cx);
        // The session's own agent, else (a row synced without its config)
        // the agent its model chip shows.
        let agent = (!new_session)
            .then(|| {
                state
                    .selected_chat_row()
                    .and_then(|chat| chat.config.as_ref())
                    .map(|config| config.harness)
                    .or_else(|| pickers.resolved(cx).harness)
            })
            .flatten()
            .and_then(|harness| pickers.agent_name(harness));
        resting_placeholder(new_session, agent.as_deref())
    }

    /// What the input says while it is empty.
    #[cfg(test)]
    pub(crate) fn shown_placeholder(&self, cx: &gpui::App) -> String {
        self.input.read(cx).placeholder.to_string()
    }

    /// Put the resting placeholder on the input when it changed. Leaves a
    /// question panel's placeholder alone while the panel is open.
    pub(super) fn sync_placeholder(&mut self, cx: &mut Context<Self>) {
        if self.wizard.is_some() {
            // Its answers are never a suggestion's to fill in.
            if self.input.read(cx).suggestion.is_some() {
                self.input.update(cx, |input, _| input.suggestion = None);
            }
            return;
        }
        // A suggested next prompt takes its place while there is one.
        let suggestion = self.offered_suggestion(cx);
        let placeholder = suggestion
            .clone()
            .unwrap_or_else(|| self.resting_placeholder(cx));
        let input = self.input.read(cx);
        if input.placeholder != placeholder || input.suggestion != suggestion {
            self.input.update(cx, |input, cx| {
                input.suggestion = suggestion;
                input.set_placeholder(placeholder, cx);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bug_is_messaged_by_name_and_a_long_name_is_cut() {
        assert_eq!(message_bug("Checkout").unwrap(), "Message Checkout…");
        assert_eq!(message_bug("  "), None);
        assert_eq!(
            message_bug("The one that keeps an eye on every release").unwrap(),
            "Message The one that keeps an eye on eve…"
        );
    }

    #[test]
    fn the_placeholder_names_the_task_or_the_agent() {
        assert_eq!(
            resting_placeholder(true, Some("Codex")),
            "Describe a task for your agent…"
        );
        assert_eq!(
            resting_placeholder(false, Some("Claude Code")),
            "Reply to Claude Code…"
        );
        assert_eq!(resting_placeholder(false, None), "Reply to your agent…");
        assert_eq!(
            resting_placeholder(false, Some("  ")),
            "Reply to your agent…"
        );
    }
}
