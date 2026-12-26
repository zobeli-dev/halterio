//! Picking a turn back up after a plan limit stopped it
//! (docs/design/quality-of-life.md, Q8).
//!
//! The switches are account-wide, in the synced registry's `preferences` rows:
//! `limitResume` holds the account's, and `limitResume:<chatId>` a session's
//! own answer once someone gave one. The wait itself belongs to the device
//! hosting the session, and travels on the session's row as
//! [`crate::NativeTurnOutcome::limit`].

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{AgentAccount, HarnessId};

/// The `preferences` row with the account-wide switch.
pub const LIMIT_RESUME_PREFERENCES_ID: &str = "limitResume";
/// Prefix of the per-session `preferences` rows.
pub const LIMIT_RESUME_PREFIX: &str = "limitResume:";
/// Automatic resumes of one message in a row, each stopped by a limit again,
/// before the person has to say so. As many as reviving a crashed turn.
pub const MAX_RESUMES: u32 = 3;
/// The furthest out a reset time can be and still be one. The longest window
/// any provider has is a month; past this it's a mistake, such as seconds read
/// as milliseconds, and waiting for it would hold the queue for good.
pub const MAX_WAIT_DAYS: i64 = 35;
/// A usage window this full is what stopped the turn. Providers round, so a
/// window that read 99.6% when the probe ran can be the one that refused it.
pub const EXHAUSTED_FRACTION: f32 = 0.995;

/// One session's switch, which wins over the account's either way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLimitResume {
    pub session_id: String,
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LimitResumePreferences {
    /// "Resume after usage limits". On by default.
    pub on: bool,
    /// Sessions with their own answer, by session id.
    pub sessions: Vec<SessionLimitResume>,
}

impl Default for LimitResumePreferences {
    fn default() -> Self {
        Self {
            on: true,
            sessions: Vec::new(),
        }
    }
}

impl LimitResumePreferences {
    /// Whether `session_id` picks up after a limit.
    pub fn resumes(&self, session_id: &str) -> bool {
        self.sessions
            .iter()
            .find(|session| session.session_id == session_id)
            .map_or(self.on, |session| session.on)
    }
}

/// Where a turn stopped by a limit stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LimitWaitState {
    /// The host sends the turn again once `resets_at` has passed.
    Waiting,
    /// Nobody said when the limit lifts, so only the person can resume.
    NoResetTime,
    /// The automatic resumes ran out, each stopped by a limit again.
    GaveUp,
    /// The reset passed so long ago, with the host off or asleep, that
    /// starting on its own would surprise the person.
    Overdue,
    /// The resume could not start.
    Failed,
}

/// A turn a plan limit stopped, and what comes next. `resets_at` is only ever
/// a time a provider gave: when nobody gave one, there is none to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitWait {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,
    pub state: LimitWaitState,
}

/// `LimitResume`'s verbs, both only meaningful on the session's host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LimitResumeAction {
    Cancel,
    ResumeNow,
}

/// Whether `at` is a reset time to wait for: ahead of `now`, and not absurdly
/// so. Rows arrive from peers, so readers check too.
pub fn believable_reset(at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    at > now && at.signed_duration_since(now) <= chrono::Duration::days(MAX_WAIT_DAYS)
}

/// When the limit `harness`'s active account is up against lifts, by the
/// account's usage windows: the latest reset of the exhausted ones, since work
/// resumes only once all of them have. `None` when no window says so, or the
/// snapshot only has it in the past (a window that reset and refused anyway).
///
/// A window names no model, so a full one can only be tied to a stop through
/// its account. An agent with one login per model provider (OpenCode, Pi) can
/// have several active, and which one refused the turn isn't known here: then
/// there is no reset time to give.
pub fn exhausted_reset(
    accounts: &[AgentAccount],
    harness: HarnessId,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let mut active = accounts
        .iter()
        .filter(|account| account.harness == harness && account.active);
    let account = active.next().filter(|_| active.next().is_none())?;
    account
        .usage_windows
        .iter()
        .filter(|window| window.used_fraction >= EXHAUSTED_FRACTION)
        .filter_map(|window| window.resets_at)
        .max()
        .filter(|at| believable_reset(*at, now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentUsageWindow;

    #[test]
    fn a_sessions_answer_wins_over_the_accounts_either_way() {
        let mut preferences = LimitResumePreferences::default();
        assert!(preferences.resumes("a"));
        preferences.sessions.push(SessionLimitResume {
            session_id: "a".into(),
            on: false,
        });
        assert!(!preferences.resumes("a"));
        assert!(preferences.resumes("b"));

        preferences.on = false;
        preferences.sessions[0].on = true;
        assert!(preferences.resumes("a"));
        assert!(!preferences.resumes("b"));
    }

    #[test]
    fn an_engine_without_the_setting_reads_as_on() {
        let preferences: LimitResumePreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(preferences, LimitResumePreferences::default());
    }

    fn account(harness: HarnessId, active: bool, windows: &[(f32, i64)]) -> AgentAccount {
        let now = Utc::now();
        let mut account: AgentAccount = serde_json::from_value(serde_json::json!({
            "id": "a", "harness": harness, "active": active,
        }))
        .unwrap();
        account.usage_windows = windows
            .iter()
            .map(|(used_fraction, minutes)| AgentUsageWindow {
                label: "Window".into(),
                used_fraction: *used_fraction,
                resets_at: Some(now + chrono::Duration::minutes(*minutes)),
            })
            .collect();
        account
    }

    #[test]
    fn only_an_exhausted_window_of_the_active_account_gives_a_reset() {
        let now = Utc::now();
        let claude = HarnessId::ClaudeCode;
        let reset = |accounts: &[AgentAccount]| exhausted_reset(accounts, claude, now);
        assert_eq!(reset(&[account(claude, true, &[(0.4, 60)])]), None);
        assert_eq!(reset(&[account(claude, false, &[(1.0, 60)])]), None);
        assert_eq!(
            reset(&[account(HarnessId::Codex, true, &[(1.0, 60)])]),
            None
        );

        let at = reset(&[account(claude, true, &[(1.0, 60), (1.0, 600), (0.5, 9000)])]).unwrap();
        let minutes = (at - now).num_minutes();
        assert!((599..=600).contains(&minutes), "{minutes}");
    }

    #[test]
    fn several_active_logins_leave_a_full_window_unattributed() {
        let now = Utc::now();
        let pi = HarnessId::Pi;
        let accounts = [
            account(pi, true, &[(1.0, 60)]),
            account(pi, true, &[(0.2, 60)]),
        ];
        assert_eq!(exhausted_reset(&accounts, pi, now), None);
        assert!(exhausted_reset(&accounts[..1], pi, now).is_some());
    }

    #[test]
    fn a_window_too_far_out_gives_no_reset_time() {
        let now = Utc::now();
        let claude = HarnessId::ClaudeCode;
        let accounts = [account(claude, true, &[(1.0, 60 * 24 * 36)])];
        assert_eq!(exhausted_reset(&accounts, claude, now), None);
        assert!(believable_reset(now + chrono::Duration::days(35), now));
        assert!(!believable_reset(DateTime::<Utc>::MAX_UTC, now));
        assert!(!believable_reset(DateTime::<Utc>::MIN_UTC, now));
    }

    #[test]
    fn a_reset_already_past_is_no_reset_time() {
        let now = Utc::now();
        let accounts = [account(HarnessId::ClaudeCode, true, &[(1.0, -5)])];
        assert_eq!(exhausted_reset(&accounts, HarnessId::ClaudeCode, now), None);
    }

    #[test]
    fn a_wait_round_trips_without_a_time_nobody_gave() {
        let wait = LimitWait {
            resets_at: None,
            state: LimitWaitState::NoResetTime,
        };
        let json = serde_json::to_string(&wait).unwrap();
        assert_eq!(json, r#"{"state":"noResetTime"}"#);
        assert_eq!(serde_json::from_str::<LimitWait>(&json).unwrap(), wait);
    }
}
