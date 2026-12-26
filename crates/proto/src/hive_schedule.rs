//! A bug's timers (H8, docs/design/hive.md §6, "Schedule"): the automations
//! whose action messages the bug's session (`message_chat`), in the words
//! the Overview, the web app and the phones show, and the draft the
//! automation editor starts a new one from. Pure, so every client shares
//! one rule.

use chrono::Utc;

use crate::HarnessId;
use crate::automations::{
    Action, ActionKind, Automation, AutomationView, AutomationsSnapshot, CheckoutMode, Delivery,
    PendingChange, Policy, RunStatus, ScheduleTrigger, SchedulePreset, SkipReason, Trigger,
    describe_trigger_in,
};

/// What the composer is filled with when the person asks the bug to set a
/// timer up itself.
pub const ASK_PREFILL: &str = "Every weekday at 9, look over the crew and tell me what’s stuck.";

/// The quiet line of an empty Schedule block.
pub fn empty_line(name: &str) -> String {
    format!("No timers. Add one, or ask {name}: “Every weekday at 9, tell me what’s stuck.”")
}

/// The line under the list for a bug whose timers can't be made from here.
pub fn ask_line(name: &str, computer: &str) -> String {
    format!("Ask {name} to set one up on {computer}")
}

/// Whether `automation` messages `chat_id`.
pub fn messages(automation: &Automation, chat_id: &str) -> bool {
    automation.action.kind == ActionKind::MessageChat
        && automation.action.chat.as_deref().map(str::trim) == Some(chat_id)
}

/// The timers in `snapshot` that message `chat_id`: the ones on first, then
/// the next to run (none last), then by name.
pub fn timers<'a>(snapshot: &'a AutomationsSnapshot, chat_id: &str) -> Vec<&'a AutomationView> {
    let mut found: Vec<&AutomationView> = snapshot
        .automations
        .iter()
        .filter(|view| messages(&view.automation, chat_id))
        .collect();
    found.sort_by(|a, b| {
        b.automation
            .enabled
            .cmp(&a.automation.enabled)
            .then_with(|| match (a.next_run_at, b.next_run_at) {
                (Some(a), Some(b)) => a.cmp(&b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.automation.name.cmp(&b.automation.name))
            .then_with(|| a.automation.id.cmp(&b.automation.id))
    });
    found
}

/// Changes an agent proposed in `snapshot` that would make a timer for
/// `chat_id`, waiting for the person's approval.
pub fn proposed<'a>(snapshot: &'a AutomationsSnapshot, chat_id: &str) -> Vec<&'a PendingChange> {
    snapshot
        .pending
        .iter()
        .filter(|change| messages(&change.proposed, chat_id))
        .collect()
}

/// When a timer fires, in plain words: its triggers other than "Run now"
/// ("Weekdays at 09:00 (Europe/Zurich)"), joined with " · "; "On demand"
/// when it has none. `name_of` names an automation a chain trigger follows.
pub fn when_words(view: &AutomationView, name_of: &dyn Fn(&str) -> Option<String>) -> String {
    let words: Vec<String> = view
        .automation
        .triggers
        .iter()
        .filter(|trigger| !matches!(trigger, Trigger::Manual))
        .map(|trigger| describe_trigger_in(trigger, name_of))
        .collect();
    if words.is_empty() {
        "On demand".into()
    } else {
        words.join(" · ")
    }
}

/// A timer's state line and whether it is drawn as a problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateLine {
    pub text: String,
    pub danger: bool,
}

/// A timer the engine stopped on an error, in the Hive's words. In the Hive
/// "Paused" is a bug's (H11), so a timer is "Stopped": the engine's
/// "Paused after 5 failures in a row. …" reads "Stopped after 5 failures in
/// a row. …", and its text for a gone session says "session" and "settled".
fn stopped_by(error: &str) -> String {
    /// The engine's words (`crate::automations` there) for a timer whose
    /// session is gone.
    const GONE: &str = "The chat this automation messages is archived or gone";
    if let Some(rest) = error.strip_prefix("Paused after ") {
        return format!("Stopped after {rest}");
    }
    // It waits for the person (DAN-120), and says so itself.
    if error.starts_with(crate::automations::NEEDS_YOUR_CHOICE) {
        return error.to_owned();
    }
    if error == GONE {
        return "Stopped: The session it messages is settled or gone".into();
    }
    format!("Stopped: {error}")
}

/// The timer's state: "Stopped: <error>" (in red), "Stopped: <reason>", "Off",
/// "Running now", else "Next <when>" with " · last: <outcome>" once a run
/// has finished. `next` is the next run in the client's own words
/// ("tomorrow 09:00"), `None` when nothing is scheduled.
pub fn state_line(view: &AutomationView, next: Option<&str>) -> StateLine {
    let plain = |text: String| StateLine {
        text,
        danger: false,
    };
    if let Some(error) = &view.error {
        return StateLine {
            text: stopped_by(error),
            danger: true,
        };
    }
    if !view.automation.enabled {
        return plain(match &view.stopped {
            Some(stop) => format!("Stopped: {}", stop.reason),
            None => "Off".into(),
        });
    }
    if view.running > 0 {
        return plain("Running now".into());
    }
    plain(match (next, last_words(view)) {
        (Some(next), Some(last)) => format!("Next {next} · last: {last}"),
        (Some(next), None) => format!("Next {next}"),
        (None, Some(last)) => format!("Last: {last}"),
        (None, None) => "No runs yet".into(),
    })
}

/// What the last finished run did: its outcome, or "skipped, <why>". The
/// engine's view names a run that ran before a skipped one, so a skip shows
/// only when nothing ran since (a look-around on a quiet project).
fn last_words(view: &AutomationView) -> Option<String> {
    let run = view.last_run.as_ref().filter(|run| run.status.is_finished())?;
    if run.status != RunStatus::Skipped {
        return Some(run.headline().to_lowercase());
    }
    Some(match &run.skip_reason {
        Some(SkipReason::Preflight(why)) => format!("skipped, {why}"),
        Some(reason) => format!("skipped, {}", reason.describe()),
        None => "skipped".into(),
    })
}

/// The state line of a timer that messages a paused bug (H11): the runs
/// nobody asked for skip, so "Skips while paused" stands where "Next …"
/// would, with the last outcome after it. A timer that is stopped, off or
/// running reads as [`state_line`] has it.
pub fn state_line_paused(view: &AutomationView, next: Option<&str>) -> StateLine {
    if view.error.is_some() || !view.automation.enabled || view.running > 0 {
        return state_line(view, next);
    }
    StateLine {
        text: match last_words(view) {
            Some(last) => format!("Skips while paused · last: {last}"),
            None => "Skips while paused".into(),
        },
        danger: false,
    }
}

/// Where a timer runs, appended to its state line when that isn't the
/// bug's own computer: " · runs on this computer", " · runs on Studio".
pub fn runs_on(computer: &str) -> String {
    format!(" · runs on {computer}")
}

/// A new timer for the bug `bug_chat_id` whose session is in `project_id`:
/// weekdays at 09:00 in `tz`, messaging the bug in its own session. The
/// agent, model and sandbox are the session's own when it runs; `harness`
/// only fills the required field. Tool calls on its turns are approved, as
/// a timer an agent makes with `create_automation` is.
pub fn message_chat_draft(
    bug_chat_id: &str,
    project_id: &str,
    harness: HarnessId,
    tz: &str,
) -> Automation {
    let now = Utc::now();
    Automation {
        id: String::new(),
        name: String::new(),
        enabled: true,
        project_id: project_id.to_owned(),
        triggers: vec![Trigger::Schedule(ScheduleTrigger {
            preset: SchedulePreset::Weekdays,
            time: Some("09:00".into()),
            minute: None,
            days: Vec::new(),
            day_of_month: None,
            at: None,
            cron: None,
            tz: tz.to_owned(),
        })],
        preflight: None,
        action: Action {
            kind: ActionKind::MessageChat,
            chat: Some(bug_chat_id.to_owned()),
            harness,
            model: None,
            reasoning: None,
            prompt: String::new(),
            skill: None,
            checkout: CheckoutMode::Local,
            sandbox: None,
            auto_approve: Some(true),
            allow_full_access: false,
        },
        policy: Policy::default(),
        delivery: Delivery::default(),
        memory: false,
        allow_self_reschedule: false,
        pr_review: false,
        prompt_file: None,
        tools: Vec::new(),
        stop_when: None,
        watcher: None,
        created_at: now,
        updated_at: now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::{AutomationRun, AutomationStop, Outcome, RunTrigger, TriggerKind};
    use chrono::{DateTime, Duration};

    fn view(id: &str, name: &str, chat: Option<&str>, kind: ActionKind) -> AutomationView {
        let mut automation = message_chat_draft(chat.unwrap_or(""), "space", HarnessId::Mock, "UTC");
        automation.id = id.into();
        automation.name = name.into();
        automation.action.kind = kind;
        automation.action.chat = chat.map(str::to_owned);
        AutomationView {
            automation,
            next_run_at: None,
            last_run: None,
            activity: Vec::new(),
            error: None,
            consecutive_failures: 0,
            running: 0,
            queued: 0,
            project_name: None,
            stopped: None,
            webhook_calls: Vec::new(),
            unheld: None,
        }
    }

    fn run(status: RunStatus, outcome: Option<Outcome>) -> AutomationRun {
        AutomationRun {
            id: "run".into(),
            automation_id: "a".into(),
            trigger: RunTrigger {
                kind: TriggerKind::Schedule,
                event_id: None,
                scheduled_for: None,
                fired_at: Utc::now(),
                catch_up: false,
                label: String::new(),
            },
            status,
            skip_reason: None,
            outcome,
            summary: None,
            error: None,
            chat_id: None,
            branch: None,
            diff_stat: None,
            notes: Vec::new(),
            read: true,
            archived: false,
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
        }
    }

    fn at(hours: i64) -> Option<DateTime<Utc>> {
        Some(DateTime::<Utc>::UNIX_EPOCH + Duration::hours(hours))
    }

    #[test]
    fn only_automations_that_message_the_bug_are_its_timers() {
        let snapshot = AutomationsSnapshot {
            automations: vec![
                view("mine", "Morning check", Some("bug"), ActionKind::MessageChat),
                // A new-session automation in the bug's project isn't one.
                view("new", "Nightly", Some("bug"), ActionKind::NewChat),
                view("other", "Other bug", Some("other"), ActionKind::MessageChat),
                view("none", "No target", None, ActionKind::MessageChat),
            ],
            ..Default::default()
        };
        let ids: Vec<&str> = timers(&snapshot, "bug")
            .iter()
            .map(|v| v.automation.id.as_str())
            .collect();
        assert_eq!(ids, ["mine"]);
        assert!(timers(&snapshot, "nobody").is_empty());
    }

    #[test]
    fn timers_on_come_first_then_the_next_to_run_then_by_name() {
        let mut off = view("off", "Aaa off", Some("bug"), ActionKind::MessageChat);
        off.automation.enabled = false;
        off.next_run_at = at(1);
        let mut later = view("later", "Later", Some("bug"), ActionKind::MessageChat);
        later.next_run_at = at(10);
        let mut soon = view("soon", "Soon", Some("bug"), ActionKind::MessageChat);
        soon.next_run_at = at(2);
        let manual_b = view("mb", "B on demand", Some("bug"), ActionKind::MessageChat);
        let manual_a = view("ma", "A on demand", Some("bug"), ActionKind::MessageChat);
        let snapshot = AutomationsSnapshot {
            automations: vec![off, manual_b, later, manual_a, soon],
            ..Default::default()
        };
        let ids: Vec<&str> = timers(&snapshot, "bug")
            .iter()
            .map(|v| v.automation.id.as_str())
            .collect();
        assert_eq!(ids, ["soon", "later", "ma", "mb", "off"]);
    }

    #[test]
    fn a_proposed_timer_for_the_bug_waits_for_approval() {
        let change = |id: &str, chat: &str, kind| PendingChange {
            id: id.into(),
            automation_id: None,
            proposed: view("", "Proposed", Some(chat), kind).automation,
            requested_by_chat: Some("bug".into()),
            note: None,
            created_at: Utc::now(),
            unheld: None,
        };
        let snapshot = AutomationsSnapshot {
            pending: vec![
                change("p1", "bug", ActionKind::MessageChat),
                change("p2", "bug", ActionKind::NewChat),
                change("p3", "other", ActionKind::MessageChat),
            ],
            ..Default::default()
        };
        let ids: Vec<&str> = proposed(&snapshot, "bug").iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["p1"]);
    }

    #[test]
    fn when_words_say_the_triggers_and_on_demand_without_any() {
        let none = |_: &str| None;
        let weekdays = view("a", "A", Some("bug"), ActionKind::MessageChat);
        assert_eq!(when_words(&weekdays, &none), "Weekdays at 09:00");

        let mut weekly = weekdays.clone();
        weekly.automation.triggers = vec![
            Trigger::Schedule(ScheduleTrigger {
                preset: SchedulePreset::Weekly,
                time: Some("16:00".into()),
                minute: None,
                days: vec![crate::automations::Weekday::Fri],
                day_of_month: None,
                at: None,
                cron: None,
                tz: "Europe/Zurich".into(),
            }),
            Trigger::Manual,
        ];
        assert_eq!(when_words(&weekly, &none), "Fri at 16:00 (Europe/Zurich)");

        let mut both = weekdays.clone();
        both.automation.triggers.push(weekly.automation.triggers[0].clone());
        assert_eq!(
            when_words(&both, &none),
            "Weekdays at 09:00 · Fri at 16:00 (Europe/Zurich)"
        );

        let mut manual = weekdays;
        manual.automation.triggers = vec![Trigger::Manual];
        assert_eq!(when_words(&manual, &none), "On demand");
    }

    #[test]
    fn the_state_line_says_what_the_timer_does_next() {
        let base = view("a", "A", Some("bug"), ActionKind::MessageChat);
        let line = |v: &AutomationView, next: Option<&str>| state_line(v, next).text;
        assert_eq!(line(&base, Some("tomorrow 09:00")), "Next tomorrow 09:00");
        assert_eq!(line(&base, None), "No runs yet");

        let mut done = base.clone();
        done.last_run = Some(run(RunStatus::Settled, Some(Outcome::Done)));
        assert_eq!(
            line(&done, Some("tomorrow 09:00")),
            "Next tomorrow 09:00 · last: done"
        );
        assert_eq!(line(&done, None), "Last: done");
        // A skip shows when nothing ran since (the engine names a run that
        // ran first); a live run isn't finished.
        let mut skipped = base.clone();
        skipped.last_run = Some(run(RunStatus::Skipped, None));
        assert_eq!(line(&skipped, Some("today 16:00")), "Next today 16:00 · last: skipped");
        skipped.last_run.as_mut().unwrap().skip_reason = Some(SkipReason::Preflight(
            "no new commits on main since the last run".into(),
        ));
        assert_eq!(
            line(&skipped, Some("Mon 09:00")),
            "Next Mon 09:00 · last: skipped, no new commits on main since the last run"
        );
        skipped.last_run.as_mut().unwrap().skip_reason = Some(SkipReason::Paused);
        assert_eq!(
            line(&skipped, None),
            "Last: skipped, the bug it messages is paused"
        );
        let mut live = base.clone();
        live.last_run = Some(run(RunStatus::Running, None));
        assert_eq!(line(&live, Some("today 16:00")), "Next today 16:00");

        let mut running = done.clone();
        running.running = 1;
        assert_eq!(line(&running, Some("today 16:00")), "Running now");

        let mut off = done.clone();
        off.automation.enabled = false;
        assert_eq!(line(&off, None), "Off");
        assert!(!state_line(&off, None).danger);

        let mut stopped = off.clone();
        stopped.stopped = Some(AutomationStop {
            reason: "Every test passes".into(),
            at: Utc::now(),
            run_id: "run".into(),
        });
        assert_eq!(line(&stopped, None), "Stopped: Every test passes");

        let mut paused = off;
        paused.error = Some("The chat this automation messages is archived or gone".into());
        let paused = state_line(&paused, None);
        assert_eq!(
            paused.text,
            "Stopped: The session it messages is settled or gone"
        );
        assert!(paused.danger);
        // A timer is never "Paused" in the Hive: that is a bug's word (H11).
        let mut failing = base.clone();
        failing.error =
            Some("Paused after 5 failures in a row. Last error: no such folder".into());
        assert_eq!(
            line(&failing, None),
            "Stopped after 5 failures in a row. Last error: no such folder"
        );
        failing.error = Some("the project is gone".into());
        assert_eq!(line(&failing, None), "Stopped: the project is gone");
        // One that waits for the person (DAN-120) hasn't stopped.
        failing.error = Some("Needs your choice: Claude Code can’t be held".into());
        assert_eq!(
            line(&failing, None),
            "Needs your choice: Claude Code can’t be held"
        );
    }

    /// H11: a paused bug's timers skip, and their row says so in place of
    /// the next run.
    #[test]
    fn a_paused_bug_s_timer_says_it_skips() {
        let base = view("a", "A", Some("bug"), ActionKind::MessageChat);
        let line = |v: &AutomationView| state_line_paused(v, Some("tomorrow 09:00")).text;
        assert_eq!(line(&base), "Skips while paused");
        let mut done = base.clone();
        done.last_run = Some(run(RunStatus::Settled, Some(Outcome::Done)));
        assert_eq!(line(&done), "Skips while paused · last: done");
        let mut off = done.clone();
        off.automation.enabled = false;
        assert_eq!(line(&off), "Off");
        let mut running = done.clone();
        running.running = 1;
        assert_eq!(line(&running), "Running now");
        let mut failing = done;
        failing.error = Some("the project is gone".into());
        assert_eq!(line(&failing), "Stopped: the project is gone");
    }

    #[test]
    fn the_editors_draft_messages_the_bug_on_weekday_mornings() {
        let draft = message_chat_draft("bug", "space", HarnessId::ClaudeCode, "Europe/Zurich");
        assert_eq!(draft.action.kind, ActionKind::MessageChat);
        assert_eq!(draft.action.chat.as_deref(), Some("bug"));
        assert_eq!(draft.project_id, "space");
        assert_eq!(draft.action.auto_approve, Some(true));
        assert!(draft.action.effective_auto_approve());
        assert_eq!(draft.action.checkout, CheckoutMode::Local);
        assert_eq!(draft.action.sandbox, None);
        assert!(!draft.memory);
        assert!(draft.enabled);
        assert!(draft.id.is_empty() && draft.name.is_empty());
        match &draft.triggers[..] {
            [Trigger::Schedule(s)] => {
                assert_eq!(s.preset, SchedulePreset::Weekdays);
                assert_eq!(s.time.as_deref(), Some("09:00"));
                assert_eq!(s.tz, "Europe/Zurich");
            }
            other => panic!("{other:?}"),
        }
        assert!(messages(&draft, "bug"));
        // It is what the engine and the clients read: the wire shape.
        let json = serde_json::to_value(&draft).unwrap();
        assert_eq!(json["action"]["kind"], "message_chat");
        assert_eq!(json["action"]["chat"], "bug");
        assert_eq!(json["action"]["autoApprove"], true);
    }

    #[test]
    fn the_blocks_lines_name_the_bug_and_its_computer() {
        assert_eq!(
            empty_line("Checkout"),
            "No timers. Add one, or ask Checkout: “Every weekday at 9, tell me what’s stuck.”"
        );
        assert_eq!(
            ask_line("Checkout", "Studio"),
            "Ask Checkout to set one up on Studio"
        );
        assert_eq!(runs_on("this computer"), " · runs on this computer");
    }
}
