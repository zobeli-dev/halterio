//! Sessions that settle on their own (docs/design/inbox.md, T3 and T4).
//! Account-wide, in the synced registry's `preferences` rows: `settle` holds
//! the account's settings, and `settle:<chatId>` holds a session's own answer
//! once someone gave it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Chat;
use crate::snooze::SidebarSnooze;

/// The `preferences` row with the account-wide switch.
pub const SETTLE_PREFERENCES_ID: &str = "settle";
/// Prefix of the per-session `preferences` rows.
pub const SETTLE_PREFIX: &str = "settle:";
/// "Settle idle sessions" can be set to this many days; 0 is off.
pub const IDLE_DAYS_CHOICES: [u32; 5] = [0, 1, 3, 7, 14];
pub const DEFAULT_IDLE_DAYS: u32 = 3;

/// One session's switch, which wins over the account's either way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSettle {
    pub session_id: String,
    pub on_merge: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SettlePreferences {
    /// "Settle a session when its pull request merges". On by default.
    pub on_merge: bool,
    /// "Settle idle sessions": days untouched, or 0 for off. 3 by default.
    pub idle_days: u32,
    /// Sessions with their own answer, by session id.
    pub sessions: Vec<SessionSettle>,
}

impl Default for SettlePreferences {
    fn default() -> Self {
        Self {
            on_merge: true,
            idle_days: DEFAULT_IDLE_DAYS,
            sessions: Vec::new(),
        }
    }
}

impl SettlePreferences {
    /// Whether a merge settles `session_id`.
    pub fn settles_on_merge(&self, session_id: &str) -> bool {
        self.sessions
            .iter()
            .find(|session| session.session_id == session_id)
            .map_or(self.on_merge, |session| session.on_merge)
    }

    /// Whether a session last touched at `touched` has been idle long enough
    /// to settle.
    pub fn idle_long_enough(&self, touched: DateTime<Utc>, now: DateTime<Utc>) -> bool {
        self.idle_days > 0 && now - touched >= chrono::Duration::days(self.idle_days.into())
    }
}

/// When someone last touched `chat`: its creation, its last message, the last
/// time it was seen, or the end of its last snooze. Reopening a session and
/// waking it by hand mark it seen, so they count too.
pub fn last_touched(chat: &Chat, snoozes: &[SidebarSnooze]) -> DateTime<Utc> {
    let woke = snoozes
        .iter()
        .filter(|snooze| snooze.session_id == chat.id)
        .filter_map(|snooze| DateTime::from_timestamp_millis(snooze.until_ms));
    [chat.last_message_at, chat.last_seen_at]
        .into_iter()
        .flatten()
        .chain(woke)
        .fold(chat.created_at, DateTime::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sessions_answer_wins_over_the_accounts_either_way() {
        let mut preferences = SettlePreferences::default();
        assert!(preferences.settles_on_merge("a"));
        preferences.sessions.push(SessionSettle {
            session_id: "a".into(),
            on_merge: false,
        });
        assert!(!preferences.settles_on_merge("a"));
        assert!(preferences.settles_on_merge("b"));

        preferences.on_merge = false;
        preferences.sessions[0].on_merge = true;
        assert!(preferences.settles_on_merge("a"));
        assert!(!preferences.settles_on_merge("b"));
    }

    #[test]
    fn idle_days_of_zero_never_settle() {
        let now = Utc::now();
        let touched = now - chrono::Duration::days(3);
        let mut preferences = SettlePreferences::default();
        assert!(preferences.idle_long_enough(touched, now));
        assert!(!preferences.idle_long_enough(touched + chrono::Duration::minutes(1), now));
        preferences.idle_days = 0;
        assert!(!preferences.idle_long_enough(now - chrono::Duration::days(400), now));
    }

    #[test]
    fn every_kind_of_touch_moves_the_clock() {
        let at = |day: u32| {
            chrono::NaiveDate::from_ymd_opt(2026, 10, day)
                .unwrap()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc()
        };
        let mut chat: Chat = serde_json::from_value(serde_json::json!({
            "id": "a", "deviceId": "d", "title": "t", "archived": false,
            "createdAt": at(1),
        }))
        .unwrap();
        assert_eq!(last_touched(&chat, &[]), at(1));
        chat.last_message_at = Some(at(3));
        assert_eq!(last_touched(&chat, &[]), at(3));
        chat.last_seen_at = Some(at(2));
        assert_eq!(last_touched(&chat, &[]), at(3));
        chat.last_seen_at = Some(at(4));
        assert_eq!(last_touched(&chat, &[]), at(4));

        let snooze = |session_id: &str| SidebarSnooze {
            session_id: session_id.into(),
            until_ms: at(9).timestamp_millis(),
        };
        assert_eq!(last_touched(&chat, &[snooze("b")]), at(4));
        assert_eq!(last_touched(&chat, &[snooze("a")]), at(9));
    }

    #[test]
    fn an_engine_without_the_setting_reads_as_on() {
        let preferences: SettlePreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(preferences, SettlePreferences::default());
    }
}
