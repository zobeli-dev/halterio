//! Upkeep for a bug (H14, docs/design/hive.md §5): two things a bug may do
//! on its own, each off until the person turns it on for that bug, because
//! each spends the person's plan.
//!
//! - *Tidy the notes* (`tidyNotes` in the bug's row): when `NOTES.md` has
//!   grown past [`TIDY_MIN_BYTES`] and changed since the last tidy-up, its
//!   host shortens it at night in one turn without tools, outside the bug's
//!   session. The old text stays beside it as [`NOTES_PREV_FILE`]; the
//!   listing says so on `NOTES.md` ([`HomeTidy`]).
//! - *Look around*: a timer the person adds from the bug's menu, an ordinary
//!   `message_chat` automation whose prompt is [`look_around_prompt`].

use serde::{Deserialize, Serialize};

/// `NOTES.md` as it was before Halterio last tidied it. Only one is kept.
pub const NOTES_PREV_FILE: &str = "NOTES.prev.md";

/// How large `NOTES.md` must be before a tidy-up is worth a turn.
pub const TIDY_MIN_BYTES: u64 = 12 * 1024;

/// When Halterio last tidied a bug's `NOTES.md`, and how large it was before
/// and after. A view says "Tidied today · 18 KB → 7 KB".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeTidy {
    /// Unix ms.
    pub at_ms: i64,
    pub before: u64,
    pub after: u64,
}

/// How a look-around message starts, so the bug's menu knows the timer is
/// there already.
pub const LOOK_AROUND_MARK: &str = "[Look around]";

/// What a look-around timer sends the bug. Read-only is asked of the lead,
/// not enforced (docs/design/hive.md §8).
pub fn look_around_prompt() -> String {
    format!(
        "{LOOK_AROUND_MARK} Start one crew session with `create_chats`, `sandbox: \"read-only\"` \
and no worktree, in your projects. Ask it to look at open pull requests, failing checks on the \
default branch and branches with no commits for 30 days, to change nothing, and to report at most \
three suggestions, each one line with why. When it reports, put its suggestions under New in your \
digest, a line each, and end your turn. Don’t start work on them until the person says so."
    )
}

/// Whether an automation's prompt is a look-around ([`look_around_prompt`]).
pub fn is_look_around(prompt: &str) -> bool {
    prompt.trim_start().starts_with(LOOK_AROUND_MARK)
}

/// The look-around timer's name.
pub fn look_around_name(bug: &str) -> String {
    format!("{bug}: look around")
}

/// The look-around timer for `bug_chat_id` (in project `project_id`, run by
/// `harness`), weekdays at 09:00 in `tz`. It skips a run when the project's
/// branch hasn't moved since the last run that ran, and runs at most once an
/// hour. On: the click that makes it is the opt-in.
pub fn look_around_automation(
    bug: &str,
    bug_chat_id: &str,
    project_id: &str,
    harness: crate::HarnessId,
    tz: &str,
) -> crate::automations::Automation {
    let mut automation =
        crate::hive_schedule::message_chat_draft(bug_chat_id, project_id, harness, tz);
    automation.name = look_around_name(bug);
    automation.action.prompt = look_around_prompt();
    automation.preflight = Some(crate::automations::Preflight::NoNewCommits { branch: None });
    automation.policy.max_runs_per_hour = 1;
    automation
}

/// Whether `bug_chat_id` has a look-around timer in `snapshot`.
pub fn has_look_around(
    snapshot: &crate::automations::AutomationsSnapshot,
    bug_chat_id: &str,
) -> bool {
    crate::hive_schedule::timers(snapshot, bug_chat_id)
        .iter()
        .any(|view| is_look_around(&view.automation.action.prompt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::{ActionKind, Preflight};

    #[test]
    fn a_tidy_round_trips_in_camel_case() {
        let tidy = HomeTidy {
            at_ms: 1_800_000_000_000,
            before: 18_000,
            after: 7_000,
        };
        let json = serde_json::to_value(tidy).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "atMs": 1_800_000_000_000_i64, "before": 18_000, "after": 7_000 })
        );
        assert_eq!(serde_json::from_value::<HomeTidy>(json).unwrap(), tidy);
    }

    #[test]
    fn the_look_around_timer_asks_for_a_read_only_crew_and_skips_when_nothing_moved() {
        let automation =
            look_around_automation("Checkout", "c1", "web", crate::HarnessId::ClaudeCode, "UTC");
        assert_eq!(automation.name, "Checkout: look around");
        assert!(automation.enabled, "the click is the opt-in");
        assert_eq!(automation.action.kind, ActionKind::MessageChat);
        assert_eq!(automation.action.chat.as_deref(), Some("c1"));
        assert!(is_look_around(&automation.action.prompt));
        assert!(automation.action.prompt.contains("`sandbox: \"read-only\"`"));
        assert!(automation.action.prompt.contains("at most three suggestions"));
        assert!(matches!(
            automation.preflight,
            Some(Preflight::NoNewCommits { branch: None })
        ));
        assert_eq!(automation.policy.max_runs_per_hour, 1);
        assert!(!is_look_around("Look over the crew"));
    }
}
