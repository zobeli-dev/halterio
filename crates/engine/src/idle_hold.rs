//! What keeps a Cloud computer awake between turns: an agent whose turn is
//! over but who still waits for something on this machine. A background
//! command or subagent dies with the machine, and a watch on a pull request
//! or a branch sees nothing while it sleeps, so the agent would never go on.
//!
//! Only for [`HOLD`] after the machine was last used: a dev server left
//! running is background work too, and the person pays for the hours.

use std::time::Duration;

/// How long after the last turn or terminal activity such work still counts.
pub(crate) const HOLD: Duration = Duration::from_secs(8 * 60 * 60);

/// Why the machine stays up though nothing runs a turn, if it does.
/// `last_used_ms` is the last turn or terminal activity (unix ms).
pub(crate) fn reason(
    background: usize,
    watching: usize,
    last_used_ms: i64,
    now_ms: i64,
) -> Option<String> {
    if now_ms.saturating_sub(last_used_ms) >= HOLD.as_millis() as i64 {
        return None;
    }
    if background > 0 {
        Some(format!("{background} chat(s) have work in the background"))
    } else if watching > 0 {
        Some(format!("{watching} watch(es) wait for something to happen"))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_agents_hold_the_machine_for_a_while() {
        let used = 1_000;
        let soon = used + HOLD.as_millis() as i64 - 1;
        assert_eq!(reason(0, 0, used, soon), None);
        assert!(reason(1, 0, used, soon).unwrap().contains("background"));
        assert!(reason(0, 2, used, soon).unwrap().contains("watch"));
        // A dev server nobody came back to: not for ever.
        assert_eq!(reason(1, 2, used, soon + 1), None);
    }
}
