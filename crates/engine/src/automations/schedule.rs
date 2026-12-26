//! Schedule math: next-run times in the automation's IANA time zone, the
//! fixed per-automation offset, missed-run (catch-up) selection and quiet
//! hours (automations.md §4.2, §4.3).

use std::str::FromStr as _;
use std::time::Duration;

use chrono::{DateTime, NaiveTime, TimeDelta, TimeZone as _, Utc};
use chrono_tz::Tz;
use halterio_proto::automations::{
    CatchUp, MIN_SCHEDULE_INTERVAL_MINUTES, QuietHours, SchedulePreset, ScheduleTrigger,
    SkipReason, parse_time,
};
use sha2::{Digest as _, Sha256};

/// Missed times older than this are dropped, not caught up or recorded.
pub(crate) const CATCH_UP_WINDOW: TimeDelta = TimeDelta::days(7);
/// A due time still counts as on time this long after it (a wake-up jitter
/// or a slow tick), so it fires as a normal run, not a catch-up.
pub(crate) const ON_TIME_GRACE: TimeDelta = TimeDelta::minutes(2);
/// At most this many missed times are recorded per tick.
const MAX_RECORDED_MISSES: usize = 50;

/// 0–90 s after its due time, derived from the automation's id: runs spread
/// out, and one automation always starts at the same moment.
pub(crate) fn fixed_offset(automation_id: &str) -> Duration {
    let digest = Sha256::digest(automation_id.as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    Duration::from_secs(u64::from_le_bytes(bytes) % 91)
}

pub(crate) fn parse_tz(tz: &str) -> Result<Tz, String> {
    let tz = tz.trim();
    if tz.is_empty() {
        return Ok(Tz::UTC);
    }
    Tz::from_str(tz).map_err(|_| format!("{tz:?} is not an IANA time zone"))
}

/// A parsed schedule trigger.
#[derive(Debug, Clone)]
pub(crate) struct Schedule {
    cron: Option<croner::Cron>,
    once: Option<DateTime<Utc>>,
    tz: Tz,
}

impl Schedule {
    pub(crate) fn parse(trigger: &ScheduleTrigger) -> Result<Self, String> {
        let tz = parse_tz(&trigger.tz)?;
        let cron = match trigger.cron_expression()? {
            Some(expression) => Some(
                croner::Cron::from_str(&expression)
                    .map_err(|err| format!("Invalid schedule {expression:?}: {err}"))?,
            ),
            None => None,
        };
        let once = match trigger.preset {
            SchedulePreset::Once => Some(trigger.at.ok_or("A one-time schedule needs a time")?),
            _ => None,
        };
        Ok(Self { cron, once, tz })
    }

    /// Validate for saving: parses, and fires at most every 5 minutes.
    pub(crate) fn validate(trigger: &ScheduleTrigger, now: DateTime<Utc>) -> Result<(), String> {
        let schedule = Self::parse(trigger)?;
        if schedule.cron.is_some() {
            let mut previous = None;
            let mut cursor = now;
            for _ in 0..12 {
                let Some(next) = schedule.next_after(cursor) else {
                    break;
                };
                if let Some(previous) = previous
                    && next - previous < TimeDelta::minutes(MIN_SCHEDULE_INTERVAL_MINUTES)
                {
                    return Err(format!(
                        "Schedules run at most every {MIN_SCHEDULE_INTERVAL_MINUTES} minutes"
                    ));
                }
                previous = Some(next);
                cursor = next;
            }
            if previous.is_none() {
                return Err("This schedule never runs".into());
            }
        }
        Ok(())
    }

    /// The first due time strictly after `after`.
    pub(crate) fn next_after(&self, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
        if let Some(once) = self.once {
            return (once > after).then_some(once);
        }
        let cron = self.cron.as_ref()?;
        let local = after.with_timezone(&self.tz);
        cron.find_next_occurrence(&local, false)
            .ok()
            .map(|t| t.with_timezone(&Utc))
    }

    /// Due times in `(after, until]`, oldest first: the newest `cap` of them.
    pub(crate) fn between(
        &self,
        after: DateTime<Utc>,
        until: DateTime<Utc>,
        cap: usize,
    ) -> Vec<DateTime<Utc>> {
        let mut out = std::collections::VecDeque::new();
        let mut cursor = after;
        // A 5-minute schedule has ~2000 due times in the 7-day window.
        for _ in 0..10_000 {
            match self.next_after(cursor) {
                Some(next) if next <= until => {
                    if out.len() == cap {
                        out.pop_front();
                    }
                    out.push_back(next);
                    cursor = next;
                }
                _ => break,
            }
        }
        out.into()
    }
}

/// What to do with the due times found since the last check.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct DuePlan {
    /// The run to start: its due time and whether it is a catch-up.
    pub fire: Option<(DateTime<Utc>, bool)>,
    /// Due times recorded as skipped.
    pub skipped: Vec<(DateTime<Utc>, SkipReason)>,
}

/// Decide over `due` (oldest first, every one already past its offset): the
/// latest fires — as a catch-up when it is late — and the rest are skipped.
/// `offline_until` is when the engine came up; due times before it were
/// missed because Halterio wasn't running rather than a sleep.
pub(crate) fn plan_due(
    due: &[DateTime<Utc>],
    now: DateTime<Utc>,
    offset: Duration,
    catch_up: CatchUp,
    offline_until: Option<DateTime<Utc>>,
) -> DuePlan {
    let Some((&latest, earlier)) = due.split_last() else {
        return DuePlan::default();
    };
    let offset = TimeDelta::from_std(offset).unwrap_or_default();
    let missed = |at: DateTime<Utc>| {
        if offline_until.is_some_and(|boot| at + offset < boot) {
            SkipReason::EngineOffline
        } else {
            SkipReason::Missed
        }
    };
    let window_start = now - CATCH_UP_WINDOW;
    let mut plan = DuePlan::default();
    let start = earlier.len().saturating_sub(MAX_RECORDED_MISSES);
    for &at in &earlier[start..] {
        if at >= window_start {
            plan.skipped.push((at, missed(at)));
        }
    }
    let late = now - (latest + offset) > ON_TIME_GRACE;
    if !late {
        plan.fire = Some((latest, false));
    } else if catch_up == CatchUp::Latest && latest >= window_start {
        plan.fire = Some((latest, true));
    } else if latest >= window_start {
        plan.skipped.push((latest, missed(latest)));
    }
    plan
}

/// Quiet hours in a time zone. `start > end` wraps past midnight.
#[derive(Debug, Clone, Copy)]
pub(crate) struct QuietWindow {
    start: NaiveTime,
    end: NaiveTime,
    tz: Tz,
}

impl QuietWindow {
    pub(crate) fn parse(quiet: &QuietHours, tz: Tz) -> Result<Self, String> {
        let time = |text: &str| -> Result<NaiveTime, String> {
            let (h, m) = parse_time(text)?;
            Ok(NaiveTime::from_hms_opt(h.into(), m.into(), 0).expect("validated"))
        };
        let window = Self {
            start: time(&quiet.start)?,
            end: time(&quiet.end)?,
            tz,
        };
        if window.start == window.end {
            return Err("Quiet hours start and end at the same time".into());
        }
        Ok(window)
    }

    pub(crate) fn contains(&self, at: DateTime<Utc>) -> bool {
        let local = at.with_timezone(&self.tz).time();
        if self.start < self.end {
            local >= self.start && local < self.end
        } else {
            local >= self.start || local < self.end
        }
    }

    /// When the quiet period containing `at` ends (`at` itself outside one).
    pub(crate) fn end_after(&self, at: DateTime<Utc>) -> DateTime<Utc> {
        if !self.contains(at) {
            return at;
        }
        let local = at.with_timezone(&self.tz);
        let mut date = local.date_naive();
        if local.time() >= self.end {
            date = date.succ_opt().unwrap_or(date);
        }
        // A DST gap at the end time: take the first valid instant after it.
        let naive = date.and_time(self.end);
        for minutes in 0..=120 {
            if let Some(end) = self
                .tz
                .from_local_datetime(&(naive + TimeDelta::minutes(minutes)))
                .earliest()
            {
                return end.with_timezone(&Utc);
            }
        }
        at + TimeDelta::hours(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::automations::Weekday;

    fn utc(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().to_utc()
    }

    fn trigger(preset: SchedulePreset, time: &str, tz: &str) -> ScheduleTrigger {
        ScheduleTrigger {
            preset,
            time: Some(time.into()),
            minute: None,
            days: Vec::new(),
            day_of_month: None,
            at: None,
            cron: None,
            tz: tz.into(),
        }
    }

    #[test]
    fn daily_runs_in_the_zone() {
        let s = Schedule::parse(&trigger(SchedulePreset::Daily, "09:07", "Europe/Zurich")).unwrap();
        // Zurich is UTC+2 in summer.
        assert_eq!(
            s.next_after(utc("2026-07-01T00:00:00Z")),
            Some(utc("2026-07-01T07:07:00Z"))
        );
        assert_eq!(
            s.next_after(utc("2026-07-01T07:07:00Z")),
            Some(utc("2026-07-02T07:07:00Z"))
        );
    }

    #[test]
    fn dst_changes_keep_the_local_time() {
        let s = Schedule::parse(&trigger(SchedulePreset::Daily, "09:00", "Europe/Zurich")).unwrap();
        // Clocks go back on 2026-10-25: 09:00 is 07:00Z before, 08:00Z after.
        assert_eq!(
            s.next_after(utc("2026-10-24T08:00:00Z")),
            Some(utc("2026-10-25T08:00:00Z"))
        );
        assert_eq!(
            s.next_after(utc("2026-10-23T12:00:00Z")),
            Some(utc("2026-10-24T07:00:00Z"))
        );
        // A time inside the spring-forward gap (02:30 on 2026-03-29) still runs that day.
        let gap =
            Schedule::parse(&trigger(SchedulePreset::Daily, "02:30", "Europe/Zurich")).unwrap();
        let next = gap.next_after(utc("2026-03-28T12:00:00Z")).unwrap();
        assert_eq!(next.date_naive().to_string(), "2026-03-29");
    }

    #[test]
    fn weekdays_skip_the_weekend() {
        let s = Schedule::parse(&trigger(SchedulePreset::Weekdays, "09:00", "UTC")).unwrap();
        // 2026-10-30 is a Friday.
        assert_eq!(
            s.next_after(utc("2026-10-30T10:00:00Z")),
            Some(utc("2026-11-02T09:00:00Z"))
        );
    }

    #[test]
    fn weekly_days_and_once() {
        let mut weekly = trigger(SchedulePreset::Weekly, "18:00", "UTC");
        weekly.days = vec![Weekday::Wed];
        let s = Schedule::parse(&weekly).unwrap();
        assert_eq!(
            s.next_after(utc("2026-10-27T00:00:00Z")),
            Some(utc("2026-10-28T18:00:00Z"))
        );
        let mut once = trigger(SchedulePreset::Once, "", "UTC");
        once.at = Some(utc("2026-11-01T12:00:00Z"));
        let s = Schedule::parse(&once).unwrap();
        assert_eq!(
            s.next_after(utc("2026-10-27T00:00:00Z")),
            Some(utc("2026-11-01T12:00:00Z"))
        );
        assert_eq!(s.next_after(utc("2026-11-01T12:00:00Z")), None);
    }

    #[test]
    fn the_minimum_interval_is_enforced() {
        let now = utc("2026-10-27T00:00:00Z");
        let mut cron = trigger(SchedulePreset::Cron, "", "UTC");
        cron.cron = Some("* * * * *".into());
        assert!(Schedule::validate(&cron, now).is_err());
        cron.cron = Some("*/5 * * * *".into());
        assert!(Schedule::validate(&cron, now).is_ok());
        cron.cron = Some("not a cron".into());
        assert!(Schedule::validate(&cron, now).is_err());
        let bad_tz = trigger(SchedulePreset::Daily, "09:00", "Mars/Olympus");
        assert!(Schedule::validate(&bad_tz, now).is_err());
    }

    #[test]
    fn long_gaps_keep_the_newest_due_times() {
        let mut cron = trigger(SchedulePreset::Cron, "", "UTC");
        cron.cron = Some("*/5 * * * *".into());
        let s = Schedule::parse(&cron).unwrap();
        let due = s.between(utc("2026-10-20T00:00:00Z"), utc("2026-10-27T00:00:00Z"), 60);
        assert_eq!(due.len(), 60);
        assert_eq!(due.last(), Some(&utc("2026-10-27T00:00:00Z")));
        assert!(due.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn the_offset_is_stable_and_bounded() {
        let a = fixed_offset("aut_one");
        assert_eq!(a, fixed_offset("aut_one"));
        assert!(a <= Duration::from_secs(90));
        let spread: std::collections::HashSet<_> =
            (0..50).map(|i| fixed_offset(&format!("aut_{i}"))).collect();
        assert!(spread.len() > 10, "offsets spread out");
    }

    #[test]
    fn on_time_runs_fire_normally() {
        let at = utc("2026-10-27T09:00:00Z");
        let plan = plan_due(
            &[at],
            at + TimeDelta::seconds(40),
            Duration::from_secs(30),
            CatchUp::Latest,
            None,
        );
        assert_eq!(plan.fire, Some((at, false)));
        assert!(plan.skipped.is_empty());
    }

    #[test]
    fn catch_up_runs_the_latest_and_skips_the_rest() {
        let due = [
            utc("2026-10-25T09:00:00Z"),
            utc("2026-10-26T09:00:00Z"),
            utc("2026-10-27T09:00:00Z"),
        ];
        let now = utc("2026-10-27T15:00:00Z");
        let plan = plan_due(&due, now, Duration::ZERO, CatchUp::Latest, None);
        assert_eq!(plan.fire, Some((due[2], true)));
        assert_eq!(
            plan.skipped,
            vec![(due[0], SkipReason::Missed), (due[1], SkipReason::Missed)]
        );

        let none = plan_due(&due, now, Duration::ZERO, CatchUp::None, Some(now));
        assert_eq!(none.fire, None);
        assert_eq!(none.skipped.len(), 3);
        assert!(
            none.skipped
                .iter()
                .all(|(_, reason)| *reason == SkipReason::EngineOffline)
        );
    }

    #[test]
    fn misses_older_than_a_week_are_dropped() {
        let now = utc("2026-10-27T12:00:00Z");
        let old = utc("2026-10-10T09:00:00Z");
        let plan = plan_due(&[old], now, Duration::ZERO, CatchUp::Latest, None);
        assert_eq!(plan, DuePlan::default());
    }

    #[test]
    fn quiet_hours_wrap_midnight() {
        let q = QuietWindow::parse(
            &QuietHours {
                start: "22:00".into(),
                end: "07:00".into(),
            },
            Tz::UTC,
        )
        .unwrap();
        assert!(q.contains(utc("2026-10-27T23:30:00Z")));
        assert!(q.contains(utc("2026-10-28T06:59:00Z")));
        assert!(!q.contains(utc("2026-10-28T07:00:00Z")));
        assert!(!q.contains(utc("2026-10-27T12:00:00Z")));
        assert_eq!(
            q.end_after(utc("2026-10-27T23:30:00Z")),
            utc("2026-10-28T07:00:00Z")
        );
        assert_eq!(
            q.end_after(utc("2026-10-28T03:00:00Z")),
            utc("2026-10-28T07:00:00Z")
        );
    }
}
