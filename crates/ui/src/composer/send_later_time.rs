//! Send later's times (IM14, docs/design/send-later.md): the menu's choices,
//! when each one sends, how a queued message shows its time, and the choice
//! remembered for next time. Plain `chrono`, no GPUI.
//!
//! Every time is a moment (epoch millis on the queue row), worked out in the
//! person's time zone when they pick it: "In 1 hour" is sixty minutes even
//! across a daylight saving change, "Tomorrow morning" is 9:00 on the next
//! calendar day whatever its length.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::shell::sidebar_snooze::{TOMORROW_HOUR, wake_label};
use crate::shell::snooze_pick::SnoozePick;

/// One choice on the Send later page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LaterChoice {
    In5Minutes,
    In10Minutes,
    In1Hour,
    TomorrowMorning,
    /// "Pick a time…": a day and a time from the picker.
    Picked,
}

/// The presets, in menu order. "Pick a time…" follows them.
pub(crate) const PRESETS: [LaterChoice; 4] = [
    LaterChoice::In5Minutes,
    LaterChoice::In10Minutes,
    LaterChoice::In1Hour,
    LaterChoice::TomorrowMorning,
];

impl LaterChoice {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::In5Minutes => "In 5 minutes",
            Self::In10Minutes => "In 10 minutes",
            Self::In1Hour => "In 1 hour",
            Self::TomorrowMorning => "Tomorrow morning",
            Self::Picked => "Pick a time…",
        }
    }

    /// When a preset sends, counted from `now` in `now`'s time zone. `None`
    /// for [`Self::Picked`], whose time is the picker's.
    pub(crate) fn at<Tz: TimeZone>(self, now: &DateTime<Tz>) -> Option<DateTime<Tz>> {
        match self {
            Self::In5Minutes => Some(now.clone() + Duration::minutes(5)),
            Self::In10Minutes => Some(now.clone() + Duration::minutes(10)),
            Self::In1Hour => Some(now.clone() + Duration::hours(1)),
            Self::TomorrowMorning => {
                let day = now.date_naive().succ_opt()?;
                let time = NaiveTime::from_hms_opt(TOMORROW_HOUR, 0, 0)?;
                now.timezone()
                    .from_local_datetime(&day.and_time(time))
                    .earliest()
            }
            Self::Picked => None,
        }
    }
}

/// How a scheduled message shows its time: `18:05`, `Tomorrow 9:00`, `Mon
/// 9:00` within a week, else the date (the Snoozed shelf's labels).
pub(crate) fn due_label(send_at_ms: i64, now: DateTime<Local>) -> String {
    match DateTime::<Utc>::from_timestamp_millis(send_at_ms) {
        Some(at) => wake_label(at.with_timezone(&Local), now),
        None => String::new(),
    }
}

/// What the menu remembers between sends: the last choice, and for a picked
/// time its hour and minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Remembered {
    pub choice: LaterChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked: Option<(u32, u32)>,
}

impl Remembered {
    /// Where "Pick a time…" starts: the remembered time, today if it is
    /// still ahead, else tomorrow. Without one, the snooze picker's start.
    pub(crate) fn pick_start(self, now: DateTime<Local>) -> SnoozePick {
        let mut pick = SnoozePick::starting(now);
        if let Some((hour, minute)) = self.picked.filter(|(h, m)| *h < 24 && *m < 60) {
            pick.hour = hour;
            pick.minute = minute;
            let mut today = pick;
            today.date = now.date_naive();
            if today.check(now).is_ok() {
                pick = today;
            }
        }
        pick
    }
}

const FILE: &str = "send-later-choice.json";

fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// The remembered choice, if one was saved and still reads.
pub(crate) fn read_remembered(data_dir: &Path) -> Option<Remembered> {
    let bytes = std::fs::read(path(data_dir)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Remember `choice` for next time. Losing it costs a click, so a failed
/// write is only logged.
pub(crate) fn remember(data_dir: &Path, remembered: Remembered) {
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let file = path(data_dir);
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&remembered)?)?;
        std::fs::rename(tmp, file)
    };
    if let Err(error) = write() {
        tracing::warn!(%error, "couldn’t remember the send-later choice");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Datelike, Timelike};
    use chrono_tz::Europe::Zurich;

    fn zurich(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<chrono_tz::Tz> {
        Zurich.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    fn local(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    #[test]
    fn presets_count_from_now() {
        let now = zurich(2026, 11, 14, 10, 30);
        assert_eq!(
            LaterChoice::In5Minutes.at(&now),
            Some(zurich(2026, 11, 14, 10, 35))
        );
        assert_eq!(
            LaterChoice::In10Minutes.at(&now),
            Some(zurich(2026, 11, 14, 10, 40))
        );
        assert_eq!(
            LaterChoice::In1Hour.at(&now),
            Some(zurich(2026, 11, 14, 11, 30))
        );
        assert_eq!(
            LaterChoice::TomorrowMorning.at(&now),
            Some(zurich(2026, 11, 15, TOMORROW_HOUR, 0))
        );
        assert_eq!(LaterChoice::Picked.at(&now), None);
    }

    #[test]
    fn a_preset_crosses_midnight_and_the_year() {
        let now = zurich(2026, 12, 31, 23, 58);
        let at = LaterChoice::In5Minutes.at(&now).unwrap();
        assert_eq!((at.year(), at.month(), at.day()), (2027, 1, 1));
        assert_eq!((at.hour(), at.minute()), (0, 3));
        // Just after midnight, "tomorrow morning" is the next day, not today.
        let now = zurich(2027, 1, 1, 0, 3);
        assert_eq!(
            LaterChoice::TomorrowMorning.at(&now),
            Some(zurich(2027, 1, 2, TOMORROW_HOUR, 0))
        );
    }

    #[test]
    fn daylight_saving_changes() {
        // Spring forward in Zurich: 2026-03-29, 02:00 → 03:00.
        let before = zurich(2026, 3, 29, 1, 30);
        let hour_later = LaterChoice::In1Hour.at(&before).unwrap();
        assert_eq!(
            (hour_later.hour(), hour_later.minute()),
            (3, 30),
            "sixty real minutes"
        );
        assert_eq!((hour_later - before).num_minutes(), 60);
        // Tomorrow morning from the evening before is 9:00 on the clock, an
        // hour less away than usual.
        let evening = zurich(2026, 3, 28, 22, 0);
        let morning = LaterChoice::TomorrowMorning.at(&evening).unwrap();
        assert_eq!(morning, zurich(2026, 3, 29, 9, 0));
        assert_eq!((morning - evening).num_hours(), 10);
        // Fall back: 2026-10-25, 03:00 → 02:00. 9:00 is still 9:00.
        let evening = zurich(2026, 10, 24, 22, 0);
        let morning = LaterChoice::TomorrowMorning.at(&evening).unwrap();
        assert_eq!(morning, zurich(2026, 10, 25, 9, 0));
        assert_eq!((morning - evening).num_hours(), 12);
        let late = zurich(2026, 10, 25, 1, 30);
        assert_eq!(
            (LaterChoice::In1Hour.at(&late).unwrap() - late).num_minutes(),
            60
        );
    }

    #[test]
    fn a_due_time_is_labelled_like_a_snooze() {
        let now = local(2026, 11, 14, 10, 30);
        let ms = |at: DateTime<Local>| at.timestamp_millis();
        assert_eq!(due_label(ms(local(2026, 11, 14, 10, 35)), now), "10:35");
        assert_eq!(
            due_label(ms(local(2026, 11, 15, 9, 0)), now),
            "Tomorrow 9:00"
        );
        let late = local(2026, 11, 14, 23, 58);
        assert_eq!(
            due_label(ms(late + Duration::minutes(5)), late),
            "Tomorrow 0:03"
        );
    }

    #[test]
    fn the_choice_is_remembered_and_a_bad_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_remembered(dir.path()), None);
        let remembered = Remembered {
            choice: LaterChoice::Picked,
            picked: Some((14, 45)),
        };
        remember(dir.path(), remembered);
        assert_eq!(read_remembered(dir.path()), Some(remembered));
        std::fs::write(path(dir.path()), b"{\"choice\":\"never\"}").unwrap();
        assert_eq!(read_remembered(dir.path()), None);
    }

    #[test]
    fn a_remembered_pick_starts_today_while_it_is_still_ahead() {
        let remembered = Remembered {
            choice: LaterChoice::Picked,
            picked: Some((14, 45)),
        };
        let morning = local(2026, 11, 14, 10, 30);
        let pick = remembered.pick_start(morning);
        assert_eq!(pick.date, morning.date_naive());
        assert_eq!((pick.hour, pick.minute), (14, 45));
        let evening = local(2026, 11, 14, 20, 0);
        let pick = remembered.pick_start(evening);
        assert_eq!(pick.date, evening.date_naive().succ_opt().unwrap());
        // Without a remembered time it starts where the snooze picker does.
        let plain = Remembered {
            choice: LaterChoice::In1Hour,
            picked: None,
        };
        assert_eq!(plain.pick_start(evening), SnoozePick::starting(evening));
    }
}
