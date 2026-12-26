//! Snoozed sessions (docs/design/inbox.md, T1). A snooze hides a session from
//! the sidebar's active list until a time, then it comes back on its own. It is
//! account-wide, in the synced registry's `preferences` rows (`snooze:<chatId>`
//! with `until` in epoch ms; 0 clears it), so every device hides the same rows.

use serde::{Deserialize, Serialize};

use crate::ChatIndicator;

/// Prefix of the per-session `preferences` rows (`snooze:<chatId>`).
pub const SNOOZE_PREFIX: &str = "snooze:";

/// One snoozed session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarSnooze {
    pub session_id: String,
    /// When it comes back, epoch ms.
    pub until_ms: i64,
}

/// Whether a session with this snooze is hidden right now. A session that asks
/// a question comes back early: the person has to answer it either way.
pub fn hides(until_ms: Option<i64>, status: ChatIndicator, now_ms: i64) -> bool {
    until_ms.is_some_and(|until| until > now_ms) && status != ChatIndicator::AwaitingInput
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snooze_hides_until_its_time_unless_the_session_asks() {
        assert!(hides(Some(2_000), ChatIndicator::Idle, 1_000));
        assert!(hides(Some(2_000), ChatIndicator::Working, 1_000));
        assert!(!hides(Some(2_000), ChatIndicator::Idle, 2_000));
        assert!(!hides(Some(2_000), ChatIndicator::AwaitingInput, 1_000));
        assert!(!hides(None, ChatIndicator::Idle, 1_000));
    }
}
