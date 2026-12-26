//! Stop conditions (IM10) with the fake host and clock.

use super::*;

/// The fake model behind [`Host::stop_check`].
#[derive(Default)]
pub(super) struct StopCheck {
    /// What the model answers; `None` is no model.
    pub answer: Mutex<Option<String>>,
    /// The questions it was asked.
    pub asked: Mutex<Vec<String>>,
    /// The chat's last reply, for runs that didn't report.
    pub reply: Mutex<Option<String>>,
}

impl StopCheck {
    pub(super) fn answer(&self, prompt: &str) -> Option<String> {
        lock(&self.asked).push(prompt.to_string());
        lock(&self.answer).clone()
    }

    fn asked(&self) -> Vec<String> {
        lock(&self.asked).clone()
    }
}

const CONDITION: &str = "Every flaky test is fixed";

/// A daily automation with a stop condition.
fn stoppable(rig: &Rig) -> Automation {
    let mut def = automation(vec![daily("09:00"), Trigger::Manual]);
    def.stop_when = Some(format!("  {CONDITION} "));
    let a = rig.service.save(def, false).unwrap();
    assert_eq!(a.stop_when.as_deref(), Some(CONDITION), "saved trimmed");
    a
}

/// One run that settles, with the agent's report when given.
async fn settle(rig: &Rig, a: &Automation, report: Option<(Outcome, &str)>) -> AutomationRun {
    let run = rig
        .service
        .run_now(&a.id, None, "Run now")
        .await
        .unwrap()
        .remove(0);
    let chat = run.chat_id.clone().unwrap();
    rig.session(&chat, SessionStatus::Working, None).await;
    if let Some((outcome, summary)) = report {
        rig.service
            .report_result(&chat, outcome, summary)
            .await
            .unwrap();
    }
    rig.session(&chat, SessionStatus::Idle, Some(DoneStatus::Completed))
        .await;
    run
}

/// Let the spawned check (and what it does) finish.
async fn settle_checks() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

fn view(rig: &Rig, id: &str) -> AutomationView {
    rig.service.snapshot().automation(id).cloned().unwrap()
}

#[tokio::test]
async fn a_met_condition_stops_the_automation_until_it_is_turned_on() {
    let rig = Rig::new("2026-10-27T10:00:00Z");
    *lock(&rig.host.stop_check.answer) = Some("MET: the last flaky test was fixed".into());
    let a = stoppable(&rig);
    let run = settle(
        &rig,
        &a,
        Some((Outcome::Done, "Fixed the last flaky test. None are left.")),
    )
    .await;
    settle_checks().await;

    let asked = rig.host.stop_check.asked();
    assert_eq!(asked.len(), 1, "one check per run");
    assert!(asked[0].contains(CONDITION), "{}", asked[0]);
    assert!(asked[0].contains("Fixed the last flaky test. None are left."));
    assert!(asked[0].contains("outcome: Done"));

    let v = view(&rig, &a.id);
    assert!(!v.automation.enabled);
    let stopped = v.stopped.clone().expect("the stop is recorded");
    assert_eq!(stopped.reason, "the last flaky test was fixed");
    assert_eq!(stopped.run_id, run.id);
    assert_eq!(v.next_run_at, None);
    assert!(
        rig.host.notices().contains(&(
            "Nightly audit".into(),
            "Stopped: the last flaky test was fixed".into()
        )),
        "{:?}",
        rig.host.notices()
    );
    let history = rig.runs(&a.id);
    assert_eq!(
        history[0].notes,
        vec!["Stopped the automation: the last flaky test was fixed".to_string()]
    );

    // The next day's run never fires.
    let due = at("2026-10-28T09:00:00Z") + offset_of(&a.id);
    rig.tick_at(due + TimeDelta::minutes(1)).await;
    assert_eq!(rig.runs(&a.id).len(), 1, "a stopped automation doesn't run");

    // Turning it on again clears the stop, and it runs on schedule.
    rig.service.set_enabled(&a.id, true).unwrap();
    let v = view(&rig, &a.id);
    assert!(v.automation.enabled);
    assert_eq!(v.stopped, None);
    assert!(v.next_run_at.is_some());
    let next = at("2026-10-29T09:00:00Z") + offset_of(&a.id);
    rig.tick_at(next).await;
    assert_eq!(rig.runs(&a.id).len(), 2);
}

#[tokio::test]
async fn saving_it_turned_on_also_clears_the_stop() {
    let rig = Rig::new("2026-10-27T10:00:00Z");
    *lock(&rig.host.stop_check.answer) = Some("MET".into());
    let a = stoppable(&rig);
    settle(&rig, &a, Some((Outcome::Done, "All fixed"))).await;
    settle_checks().await;
    let v = view(&rig, &a.id);
    assert_eq!(
        v.stopped.as_ref().map(|s| s.reason.as_str()),
        Some(CONDITION),
        "a bare MET reads as the condition"
    );
    let mut again = v.automation.clone();
    again.enabled = true;
    rig.service.save(again, false).unwrap();
    assert_eq!(view(&rig, &a.id).stopped, None);
}

#[tokio::test]
async fn not_met_no_model_and_no_verdict_keep_it_running() {
    let rig = Rig::new("2026-10-27T10:00:00Z");
    let a = stoppable(&rig);
    for answer in [
        Some("NOT MET"),
        None,
        Some("The condition seems met to me"),
        Some(""),
    ] {
        *lock(&rig.host.stop_check.answer) = answer.map(str::to_string);
        settle(&rig, &a, Some((Outcome::Done, "Fixed one, two left"))).await;
        settle_checks().await;
        let v = view(&rig, &a.id);
        assert!(v.automation.enabled, "{answer:?}");
        assert_eq!(v.stopped, None, "{answer:?}");
    }
    assert_eq!(rig.host.stop_check.asked().len(), 4);
    assert!(
        !rig.host
            .notices()
            .iter()
            .any(|(_, body)| body.starts_with("Stopped")),
    );
}

#[tokio::test]
async fn failed_runs_and_conditions_off_are_never_checked() {
    let rig = Rig::new("2026-10-27T10:00:00Z");
    *lock(&rig.host.stop_check.answer) = Some("MET: done".into());
    let a = stoppable(&rig);
    settle(&rig, &a, Some((Outcome::Failed, "Couldn't build"))).await;
    // An errored turn.
    let run = rig
        .service
        .run_now(&a.id, None, "Run now")
        .await
        .unwrap()
        .remove(0);
    let chat = run.chat_id.clone().unwrap();
    rig.session(&chat, SessionStatus::Working, None).await;
    rig.session(&chat, SessionStatus::Errored, Some(DoneStatus::Errored))
        .await;
    settle_checks().await;
    assert!(rig.host.stop_check.asked().is_empty());
    assert!(view(&rig, &a.id).automation.enabled);

    // Without a condition there is no check either.
    let mut plain = automation(vec![daily("10:00"), Trigger::Manual]);
    plain.name = "Plain".into();
    let plain = rig.service.save(plain, false).unwrap();
    settle(&rig, &plain, Some((Outcome::Done, "ok"))).await;
    settle_checks().await;
    assert!(rig.host.stop_check.asked().is_empty());
}

#[tokio::test]
async fn without_a_report_the_last_reply_is_judged_once() {
    let rig = Rig::new("2026-10-27T10:00:00Z");
    *lock(&rig.host.stop_check.answer) = Some("NOT MET".into());
    *lock(&rig.host.stop_check.reply) = Some("Two flaky tests are left.".into());
    let a = stoppable(&rig);
    let run = settle(&rig, &a, None).await;
    settle_checks().await;
    let asked = rig.host.stop_check.asked();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].contains("Two flaky tests are left."),
        "{}",
        asked[0]
    );
    assert!(asked[0].contains("outcome: No report"));
    // A report after the chat settled files the run again, but the
    // condition was already checked for it.
    rig.service
        .report_result(run.chat_id.as_deref().unwrap(), Outcome::Done, "All fixed")
        .await
        .unwrap();
    settle_checks().await;
    assert_eq!(rig.host.stop_check.asked().len(), 1);

    // Nothing to judge at all: no check, and it keeps running.
    *lock(&rig.host.stop_check.reply) = None;
    settle(&rig, &a, None).await;
    settle_checks().await;
    assert_eq!(rig.host.stop_check.asked().len(), 1);
    assert!(view(&rig, &a.id).automation.enabled);
}

#[tokio::test]
async fn a_stop_condition_needs_a_schedule_or_an_event() {
    let rig = Rig::new("2026-10-27T10:00:00Z");
    let mut def = automation(vec![Trigger::Manual]);
    def.stop_when = Some("done".into());
    let err = rig.service.save(def.clone(), false).unwrap_err();
    assert!(err.to_string().contains("schedule or an event"), "{err}");
    def.stop_when = Some("   ".into());
    let a = rig.service.save(def, false).unwrap();
    assert_eq!(a.stop_when, None, "a blank condition is no condition");
    let mut long = automation(vec![daily("09:00")]);
    long.stop_when = Some("x".repeat(halterio_proto::automations::MAX_STOP_WHEN_CHARS + 1));
    assert!(rig.service.save(long, false).is_err());
}
