//! "Schedule" in a bug's Overview on the phones (H8, docs/design/hive.md
//! §6): the timers on the bug's computer that message the bug, in the words
//! the desktop shows (`halterio_proto::hive_schedule`). The app reads them
//! with `ListAutomations` on the bug's computer and passes the reply here.
//! A phone has no automation editor: no "Add…"; the switch
//! (`SetAutomationEnabled`, the `admin` scope) only where the pairing allows
//! it.

use chrono::{DateTime, FixedOffset, Utc};
use halterio_proto::automations::{AutomationView, AutomationsSnapshot};
use halterio_proto::hive_schedule::{proposed, state_line, state_line_paused, timers, when_words};

use crate::LinkError;

/// One timer that messages the bug.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveTimer {
    pub id: String,
    pub name: String,
    /// When it fires: "Weekdays at 09:00 (Europe/Zurich)", "When its webhook
    /// is called", "On demand".
    pub when: String,
    /// "Next tomorrow 09:00 · last: done", "Off", "Stopped: <error>", and
    /// for a paused bug "Skips while paused · last: done", …
    pub line: String,
    /// The line is a problem (a stopped timer), drawn in the danger colour.
    pub problem: bool,
    /// The switch: on, and not paused or stopped.
    pub on: bool,
    /// Its next run, ms since the epoch.
    pub next_run_ms: Option<i64>,
}

/// A bug's Schedule block.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveSchedule {
    /// The ones on first, then the next to run, then by name.
    pub timers: Vec<HiveTimer>,
    /// Timers an agent proposed for the bug, waiting for the person's
    /// approval ("Waiting for your approval"): their names ("A new timer"
    /// when unnamed). Approving needs a computer.
    pub waiting: Vec<String>,
}

/// What a Schedule block says while it has no timers to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HiveScheduleStatus {
    /// The first read hasn't answered yet.
    Reading,
    /// The bug's Cloud computer is asleep: the phone doesn't wake it to read.
    Asleep,
    /// The read failed.
    Failed,
    /// The bug's computer runs a Halterio without `ListAutomations` for a
    /// paired device.
    Outdated,
    /// Read, and none message the bug.
    Empty,
}

/// A run's time in the person's words (desktop `automations::when`):
/// "today 09:00", "tomorrow 09:00", else "Mon Nov 30, 09:00".
fn next_words(at: DateTime<Utc>, now: DateTime<Utc>, zone: FixedOffset) -> String {
    let local = at.with_timezone(&zone);
    let today = now.with_timezone(&zone).date_naive();
    if local.date_naive() == today {
        format!("today {}", local.format("%H:%M"))
    } else if Some(local.date_naive()) == today.succ_opt() {
        format!("tomorrow {}", local.format("%H:%M"))
    } else {
        local.format("%a %b %-d, %H:%M").to_string()
    }
}

/// The switch as the engine has it.
fn engine_on(view: &AutomationView) -> bool {
    view.automation.enabled && view.error.is_none() && view.stopped.is_none()
}

/// `bug_id`'s Schedule from a `ListAutomations` reply (`AutomationsSnapshot`
/// JSON) of its computer. `utc_offset_minutes` is the phone's offset from
/// UTC, for "today" and "tomorrow". `paused` is the bug's row's (H11): its
/// timers skip, and say so (desktop `shell/hive/schedule.rs`).
#[uniffi::export]
pub fn hive_schedule(
    snapshot_json: String,
    bug_id: String,
    now_ms: i64,
    utc_offset_minutes: i32,
    paused: bool,
) -> Result<HiveSchedule, LinkError> {
    let snapshot: AutomationsSnapshot =
        serde_json::from_str(&snapshot_json).map_err(|err| LinkError::Failed {
            message: format!("ListAutomations: {err}"),
        })?;
    let zone = FixedOffset::east_opt(utc_offset_minutes.saturating_mul(60))
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC"));
    let now = DateTime::<Utc>::from_timestamp_millis(now_ms).unwrap_or_default();
    let name_of = |id: &str| snapshot.automation(id).map(|view| view.automation.name.clone());
    let timers = timers(&snapshot, &bug_id)
        .into_iter()
        .map(|view| {
            let next = view.next_run_at.map(|at| next_words(at, now, zone));
            let line = if paused {
                state_line_paused(view, next.as_deref())
            } else {
                state_line(view, next.as_deref())
            };
            HiveTimer {
                id: view.automation.id.clone(),
                name: view.automation.name.clone(),
                when: when_words(view, &name_of),
                line: line.text,
                problem: line.danger,
                on: engine_on(view),
                next_run_ms: view.next_run_at.map(|at| at.timestamp_millis()),
            }
        })
        .collect();
    let waiting = proposed(&snapshot, &bug_id)
        .into_iter()
        .map(|change| {
            let name = change.proposed.name.trim();
            if name.is_empty() {
                "A new timer".to_owned()
            } else {
                name.to_owned()
            }
        })
        .collect();
    Ok(HiveSchedule { timers, waiting })
}

/// The Schedule block's quiet line while it lists nothing. `computer` is the
/// bug's computer's place ("Studio", "the Cloud computer").
#[uniffi::export]
pub fn hive_schedule_status_line(status: HiveScheduleStatus, computer: String) -> String {
    match status {
        HiveScheduleStatus::Reading => "Reading the timers…".into(),
        HiveScheduleStatus::Asleep => {
            let mut chars = computer.chars();
            let first: String = chars.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            format!("{first}{} is asleep: its timers show when it’s back", chars.as_str())
        }
        HiveScheduleStatus::Failed => format!("Couldn’t read the timers on {computer}"),
        HiveScheduleStatus::Outdated => format!("Update {computer} to see its timers here"),
        HiveScheduleStatus::Empty => "No timers".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::HarnessId;
    use halterio_proto::automations::ActionKind;
    use halterio_proto::hive_schedule::message_chat_draft;

    /// 2026-11-24 10:00 UTC, a Tuesday.
    const NOW: i64 = 1_795_514_400_000;
    const HOUR: i64 = 3_600_000;

    fn view(id: &str, name: &str, chat: &str, next_ms: Option<i64>) -> serde_json::Value {
        let mut automation = message_chat_draft(chat, "space", HarnessId::Mock, "UTC");
        automation.id = id.into();
        automation.name = name.into();
        let mut view = serde_json::json!({ "automation": automation });
        if let Some(next) = next_ms {
            view["nextRunAt"] =
                serde_json::to_value(DateTime::<Utc>::from_timestamp_millis(next).unwrap()).unwrap();
        }
        view
    }

    fn snapshot() -> String {
        let mut off = view("off", "Friday notes", "bug", None);
        off["automation"]["enabled"] = false.into();
        let mut broken = view("broken", "Broken", "bug", None);
        broken["error"] = "the project is gone".into();
        let mut new_chat = view("new", "Nightly", "bug", Some(NOW + HOUR));
        new_chat["automation"]["action"]["kind"] =
            serde_json::to_value(ActionKind::NewChat).unwrap();
        let mut pending = serde_json::to_value(message_chat_draft("bug", "space", HarnessId::Mock, "UTC")).unwrap();
        pending["name"] = "".into();
        serde_json::json!({
            "automations": [
                off,
                view("soon", "Morning check", "bug", Some(NOW + 23 * HOUR)),
                view("today", "Look around", "bug", Some(NOW + 2 * HOUR)),
                view("later", "Weekly", "bug", Some(NOW + 72 * HOUR)),
                broken,
                new_chat,
                view("other", "Someone else's", "other", Some(NOW)),
            ],
            "pending": [
                {"id": "p1", "proposed": pending, "createdAt": "2026-11-24T09:00:00Z"},
            ],
        })
        .to_string()
    }

    #[test]
    fn the_bugs_timers_in_order_with_their_lines() {
        let schedule = hive_schedule(snapshot(), "bug".into(), NOW, 0, false).unwrap();
        let ids: Vec<&str> = schedule.timers.iter().map(|t| t.id.as_str()).collect();
        // On first, the next to run first, none last; then the ones off.
        assert_eq!(ids, ["today", "soon", "later", "broken", "off"]);
        let lines: Vec<&str> = schedule.timers.iter().map(|t| t.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "Next today 12:00",
                "Next tomorrow 09:00",
                "Next Fri Nov 27, 10:00",
                "Stopped: the project is gone",
                "Off",
            ]
        );
        assert!(schedule.timers[3].problem && !schedule.timers[3].on);
        assert!(!schedule.timers[4].on && schedule.timers[0].on);
        assert!(schedule.timers[0].when.contains("09:00"), "{}", schedule.timers[0].when);
        assert_eq!(schedule.timers[0].next_run_ms, Some(NOW + 2 * HOUR));
        assert_eq!(schedule.waiting, ["A new timer"]);
        // Nine hours west, tomorrow 09:00 UTC is midnight local: still
        // tomorrow; today 12:00 UTC is 03:00 local.
        let west = hive_schedule(snapshot(), "bug".into(), NOW, -9 * 60, false).unwrap();
        assert_eq!(west.timers[0].line, "Next today 03:00");
        assert!(hive_schedule("[]".into(), "bug".into(), NOW, 0, false).is_err());
        let empty = hive_schedule("{\"automations\":[]}".into(), "bug".into(), NOW, 0, false).unwrap();
        assert!(empty.timers.is_empty() && empty.waiting.is_empty());
        // Paused: an on timer says it skips; one that is off or broken says so.
        let paused = hive_schedule(snapshot(), "bug".into(), NOW, 0, true).unwrap();
        let lines: Vec<&str> = paused.timers.iter().map(|t| t.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "Skips while paused",
                "Skips while paused",
                "Skips while paused",
                "Stopped: the project is gone",
                "Off",
            ]
        );
    }

    /// The phones' demo reads a recorded-shape snapshot: it must parse, and
    /// show what the demo means to show.
    #[test]
    fn the_demo_snapshot_reads() {
        let json = include_str!("../../../apps/ios/Halterio/Resources/Demo/hive-timers.json");
        // 2026-11-24 10:00 UTC.
        let schedule = hive_schedule(json.into(), "hive-scout".into(), NOW, 60, false).unwrap();
        let names: Vec<&str> = schedule.timers.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Morning check", "Friday dependency sweep"]);
        assert_eq!(schedule.timers[0].line, "Next tomorrow 09:00 · last: done");
        assert!(schedule.timers[0].when.starts_with("Weekdays"), "{}", schedule.timers[0].when);
        assert_eq!(schedule.timers[1].line, "Off");
        assert!(!schedule.timers[1].on);
        assert_eq!(schedule.waiting, ["Weekly accessibility pass"]);
    }

    #[test]
    fn a_block_without_timers_says_why() {
        let line = |status| hive_schedule_status_line(status, "the Cloud computer".into());
        assert_eq!(line(HiveScheduleStatus::Reading), "Reading the timers…");
        assert_eq!(
            line(HiveScheduleStatus::Asleep),
            "The Cloud computer is asleep: its timers show when it’s back"
        );
        assert_eq!(
            line(HiveScheduleStatus::Failed),
            "Couldn’t read the timers on the Cloud computer"
        );
        assert_eq!(
            line(HiveScheduleStatus::Outdated),
            "Update the Cloud computer to see its timers here"
        );
        assert_eq!(line(HiveScheduleStatus::Empty), "No timers");
    }
}
