//! Snoozed sessions on the phones (docs/design/inbox.md, T1 and T21): what
//! the iOS and Android apps need to hide, shelve and wake sessions the way the
//! desktop does.
//!
//! - [`sidebar_snoozes`]: the snoozes a host publishes in
//!   `WatchSidebarPreferences` (`SidebarPreferencesState.snoozes`, from the
//!   account's `snooze:<chatId>` rows).
//! - [`snooze_hides`], [`snoozed_shelf`], [`snooze_activity_ms`],
//!   [`next_snooze_wake_ms`]: which sessions leave the list, the Snoozed
//!   shelf (soonest first), where a woken session sorts, and when to look
//!   again. The rule itself is `halterio_proto::snooze::hides`.
//! - [`snooze_presets`], [`snooze_wake_label`]: the desktop's presets and
//!   wake labels, ported from `crates/ui/src/shell/sidebar_snooze.rs`.
//!
//! Time zones stay with the apps: they pass the local wall-clock time
//! ([`LocalTime`]) and turn a preset's [`SnoozeWhen::At`] back into an
//! instant with their own calendar, so daylight saving is theirs to get right
//! and this crate needs no time zone database on the phone.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

use crate::side_chats::{ChatNode, ChatStatus};

/// The hour the Tomorrow and Next week presets wake at (the desktop's
/// `TOMORROW_HOUR`).
pub const TOMORROW_HOUR: u32 = 9;
/// This evening's hour, offered before [`EVENING_CUTOFF_HOUR`].
pub const EVENING_HOUR: u32 = 18;
pub const EVENING_CUTOFF_HOUR: u32 = 17;

/// One snoozed session, as a host publishes it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionSnooze {
    pub session_id: String,
    /// When it comes back, ms since the epoch.
    pub until_ms: i64,
}

/// A local wall-clock time, in the phone's time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

/// When a preset ends.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SnoozeWhen {
    /// This long from now (In 1 hour).
    After { minutes: u32 },
    /// At this local time; the app resolves it in its time zone.
    At { time: LocalTime },
}

/// One choice of the Snooze sheet.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SnoozePreset {
    pub label: String,
    pub ends: SnoozeWhen,
}

/// The snoozes in a `WatchSidebarPreferences` item (`SidebarPreferencesState`),
/// cleared ones left out. Empty for an item without any, or one that doesn't
/// parse.
#[uniffi::export]
pub fn sidebar_snoozes(preferences_json: String) -> Vec<SessionSnooze> {
    #[derive(serde::Deserialize)]
    struct Preferences {
        #[serde(default)]
        snoozes: Vec<halterio_proto::snooze::SidebarSnooze>,
    }
    let Ok(preferences) = serde_json::from_str::<Preferences>(&preferences_json) else {
        return Vec::new();
    };
    preferences
        .snoozes
        .into_iter()
        .filter(|snooze| snooze.until_ms > 0)
        .map(|snooze| SessionSnooze {
            session_id: snooze.session_id,
            until_ms: snooze.until_ms,
        })
        .collect()
}

/// Whether a session with this snooze is hidden right now: until its time,
/// unless it asks a question (`status` is what the app groups it by).
#[uniffi::export]
pub fn snooze_hides(until_ms: Option<i64>, status: ChatStatus, now_ms: i64) -> bool {
    halterio_proto::snooze::hides(until_ms, status.into(), now_ms)
}

/// The Snoozed shelf: the sessions among `chats` that a snooze hides now,
/// soonest first. Settled sessions stay on the Settled shelf instead.
#[uniffi::export]
pub fn snoozed_shelf(
    snoozes: Vec<SessionSnooze>,
    chats: Vec<ChatNode>,
    now_ms: i64,
) -> Vec<SessionSnooze> {
    let mut rows: Vec<SessionSnooze> = snoozes
        .into_iter()
        .filter(|snooze| {
            chats.iter().any(|chat| {
                chat.id == snooze.session_id
                    && !chat.archived
                    && snooze_hides(Some(snooze.until_ms), chat.status, now_ms)
            })
        })
        .collect();
    rows.sort_by(|a, b| (a.until_ms, &a.session_id).cmp(&(b.until_ms, &b.session_id)));
    // A session listed twice keeps its soonest row.
    let mut seen = std::collections::HashSet::new();
    rows.retain(|row| seen.insert(row.session_id.clone()));
    rows
}

/// Where a session sorts by activity: a snooze that has ended counts as
/// activity when it ended, so a woken session comes back near the top
/// instead of where it was.
#[uniffi::export]
pub fn snooze_activity_ms(activity_ms: i64, until_ms: Option<i64>, now_ms: i64) -> i64 {
    match until_ms {
        Some(until) if until <= now_ms && until > activity_ms => until,
        _ => activity_ms,
    }
}

/// When the soonest snooze still running ends: the one moment the app needs
/// to look again (no polling in between). None when nothing is snoozed.
#[uniffi::export]
pub fn next_snooze_wake_ms(snoozes: Vec<SessionSnooze>, now_ms: i64) -> Option<i64> {
    snoozes
        .iter()
        .map(|snooze| snooze.until_ms)
        .filter(|until| *until > now_ms)
        .min()
}

fn naive(time: LocalTime) -> Option<NaiveDateTime> {
    Some(
        NaiveDate::from_ymd_opt(time.year, time.month, time.day)?
            .and_time(NaiveTime::from_hms_opt(time.hour, time.minute, 0)?),
    )
}

fn local(at: NaiveDateTime) -> LocalTime {
    LocalTime {
        year: at.year(),
        month: at.month(),
        day: at.day(),
        hour: at.hour(),
        minute: at.minute(),
    }
}

fn at_hour(day: NaiveDate, hour: u32) -> Option<SnoozeWhen> {
    Some(SnoozeWhen::At {
        time: local(day.and_hms_opt(hour, 0, 0)?),
    })
}

/// In an hour, this evening (18:00, before 17:00 only), tomorrow morning and
/// next Monday morning (left out on Sundays, when it is tomorrow), as the
/// desktop's session menu offers them. Empty for a `now` that isn't a date.
#[uniffi::export]
pub fn snooze_presets(now: LocalTime) -> Vec<SnoozePreset> {
    let Some(now) = naive(now) else {
        return Vec::new();
    };
    let today = now.date();
    let mut presets = vec![SnoozePreset {
        label: "In 1 hour".into(),
        ends: SnoozeWhen::After { minutes: 60 },
    }];
    if now.hour() < EVENING_CUTOFF_HOUR
        && let Some(when) = at_hour(today, EVENING_HOUR)
    {
        presets.push(SnoozePreset {
            label: "This evening".into(),
            ends: when,
        });
    }
    if let Some(when) = today.succ_opt().and_then(|day| at_hour(day, TOMORROW_HOUR)) {
        presets.push(SnoozePreset {
            label: "Tomorrow".into(),
            ends: when,
        });
    }
    let to_monday = 7 - i64::from(now.weekday().num_days_from_monday());
    if to_monday > 1
        && let Some(when) = at_hour(today + Duration::days(to_monday), TOMORROW_HOUR)
    {
        presets.push(SnoozePreset {
            label: "Next week".into(),
            ends: when,
        });
    }
    presets
}

/// When a snooze ends, as the shelf and the sheet say it: `18:00`,
/// `Tomorrow 9:00`, `Mon 9:00` within a week, else `Nov 3` (the desktop's
/// `wake_label`). Empty for a time that isn't a date.
#[uniffi::export]
pub fn snooze_wake_label(until: LocalTime, now: LocalTime) -> String {
    let (Some(until), Some(now)) = (naive(until), naive(now)) else {
        return String::new();
    };
    let (day, today) = (until.date(), now.date());
    let time = until.format("%-H:%M");
    if day == today {
        time.to_string()
    } else if Some(day) == today.succ_opt() {
        format!("Tomorrow {time}")
    } else if day > today && day < today + Duration::days(7) {
        format!("{} {time}", until.format("%a"))
    } else {
        until.format("%b %-d").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> LocalTime {
        LocalTime {
            year,
            month,
            day,
            hour,
            minute,
        }
    }

    fn node(id: &str, status: ChatStatus, archived: bool) -> ChatNode {
        ChatNode {
            id: id.into(),
            parent_chat_id: None,
            archived,
            status,
            branch: None,
            activity_ms: 0,
        }
    }

    fn snooze(id: &str, until_ms: i64) -> SessionSnooze {
        SessionSnooze {
            session_id: id.into(),
            until_ms,
        }
    }

    #[test]
    fn snoozes_come_from_the_sidebar_preferences() {
        let json = r#"{"revision":3,"synced":true,"initialized":true,
            "snoozes":[{"sessionId":"a","untilMs":2000},{"sessionId":"b","untilMs":0}],
            "hive":[]}"#;
        assert_eq!(sidebar_snoozes(json.into()), vec![snooze("a", 2_000)]);
        assert!(sidebar_snoozes(r#"{"synced":true,"initialized":true}"#.into()).is_empty());
        assert!(sidebar_snoozes("not json".into()).is_empty());
    }

    #[test]
    fn a_snooze_hides_until_its_time_unless_the_session_asks() {
        assert!(snooze_hides(Some(2_000), ChatStatus::Idle, 1_000));
        assert!(snooze_hides(Some(2_000), ChatStatus::Completed, 1_000));
        assert!(!snooze_hides(Some(2_000), ChatStatus::Idle, 2_000));
        assert!(!snooze_hides(Some(2_000), ChatStatus::AwaitingInput, 1_000));
        assert!(!snooze_hides(None, ChatStatus::Idle, 1_000));
    }

    #[test]
    fn the_shelf_lists_hidden_sessions_soonest_first() {
        let chats = vec![
            node("late", ChatStatus::Idle, false),
            node("soon", ChatStatus::Working, false),
            node("woken", ChatStatus::Idle, false),
            node("asks", ChatStatus::AwaitingInput, false),
            node("settled", ChatStatus::Idle, true),
        ];
        let snoozes = vec![
            snooze("late", 9_000),
            snooze("soon", 3_000),
            snooze("woken", 500),
            snooze("asks", 5_000),
            snooze("settled", 5_000),
            snooze("gone", 5_000),
        ];
        let shelf = snoozed_shelf(snoozes, chats, 1_000);
        let ids: Vec<&str> = shelf.iter().map(|row| row.session_id.as_str()).collect();
        assert_eq!(ids, ["soon", "late"]);
        // Two computers publishing the same session: its soonest row.
        let twice = snoozed_shelf(
            vec![snooze("a", 9_000), snooze("b", 5_000), snooze("a", 3_000)],
            vec![
                node("a", ChatStatus::Idle, false),
                node("b", ChatStatus::Idle, false),
            ],
            1_000,
        );
        assert_eq!(twice, vec![snooze("a", 3_000), snooze("b", 5_000)]);
    }

    #[test]
    fn a_woken_session_sorts_as_if_it_moved_when_it_woke() {
        assert_eq!(snooze_activity_ms(100, Some(500), 1_000), 500);
        // Still snoozed, or newer activity since: unchanged.
        assert_eq!(snooze_activity_ms(100, Some(5_000), 1_000), 100);
        assert_eq!(snooze_activity_ms(800, Some(500), 1_000), 800);
        assert_eq!(snooze_activity_ms(100, None, 1_000), 100);
    }

    #[test]
    fn the_next_wake_is_the_soonest_running_snooze() {
        let snoozes = vec![snooze("a", 500), snooze("b", 4_000), snooze("c", 2_000)];
        assert_eq!(next_snooze_wake_ms(snoozes, 1_000), Some(2_000));
        assert_eq!(next_snooze_wake_ms(vec![snooze("a", 500)], 1_000), None);
    }

    fn labels(now: LocalTime) -> Vec<String> {
        snooze_presets(now).into_iter().map(|p| p.label).collect()
    }

    #[test]
    fn presets_match_the_desktop() {
        // Thursday 2026-11-19, 10:30.
        let now = at(2026, 11, 19, 10, 30);
        let presets = snooze_presets(now);
        assert_eq!(
            presets,
            vec![
                SnoozePreset {
                    label: "In 1 hour".into(),
                    ends: SnoozeWhen::After { minutes: 60 }
                },
                SnoozePreset {
                    label: "This evening".into(),
                    ends: SnoozeWhen::At {
                        time: at(2026, 11, 19, 18, 0)
                    }
                },
                SnoozePreset {
                    label: "Tomorrow".into(),
                    ends: SnoozeWhen::At {
                        time: at(2026, 11, 20, 9, 0)
                    }
                },
                SnoozePreset {
                    label: "Next week".into(),
                    ends: SnoozeWhen::At {
                        time: at(2026, 11, 23, 9, 0)
                    }
                },
            ]
        );
        // From 17:00 the evening is no longer offered.
        assert_eq!(
            labels(at(2026, 11, 19, 17, 0)),
            ["In 1 hour", "Tomorrow", "Next week"]
        );
        // On a Sunday, next week is tomorrow.
        assert_eq!(
            labels(at(2026, 11, 22, 8, 0)),
            ["In 1 hour", "This evening", "Tomorrow"]
        );
        // Across a month and a year.
        let presets = snooze_presets(at(2026, 12, 31, 20, 0));
        assert_eq!(
            presets[1].ends,
            SnoozeWhen::At {
                time: at(2027, 1, 1, 9, 0)
            }
        );
        assert!(snooze_presets(at(2026, 2, 30, 9, 0)).is_empty());
    }

    #[test]
    fn wake_labels_match_the_desktop() {
        let now = at(2026, 11, 19, 10, 30);
        assert_eq!(snooze_wake_label(at(2026, 11, 19, 18, 0), now), "18:00");
        assert_eq!(snooze_wake_label(at(2026, 11, 19, 11, 5), now), "11:05");
        assert_eq!(
            snooze_wake_label(at(2026, 11, 20, 9, 0), now),
            "Tomorrow 9:00"
        );
        assert_eq!(snooze_wake_label(at(2026, 11, 23, 9, 0), now), "Mon 9:00");
        assert_eq!(snooze_wake_label(at(2026, 11, 26, 9, 0), now), "Nov 26");
        assert_eq!(snooze_wake_label(at(2026, 11, 18, 9, 0), now), "Nov 18");
        assert_eq!(snooze_wake_label(at(2026, 13, 1, 9, 0), now), "");
    }
}
