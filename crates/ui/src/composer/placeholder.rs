//! The composer's resting placeholder (docs/design/halterio-identity.md §8):
//! "Describe a task for your agent…" on the new-session canvas, "Reply to
//! {agent}…" in a session. A question panel borrows the input with its own
//! placeholder and keeps it until the panel goes.

use gpui::{Context, SharedString};

use super::Composer;

/// The new-session placeholder.
pub(crate) const NEW_SESSION: &str = "Describe a task for your agent…";
/// A session whose agent has no name we know.
pub(crate) const REPLY_UNNAMED: &str = "Reply to your agent…";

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
