//! An automation that stopped itself because its stop condition was met
//! (IM10): the list row's words and the strip on its page, with Resume.

use gpui::{AnyElement, Context, div, prelude::*, px};
use halterio_proto::automations::{Automation, AutomationRun, AutomationStop, AutomationView};

use super::{AutomationsPage, ago};
use crate::icons;
use crate::settings::widgets;
use crate::theme::Theme;

/// The list row's line under the name: "Stopped: <reason>".
pub(super) fn row_line(view: &AutomationView) -> Option<String> {
    view.stopped
        .as_ref()
        .filter(|_| !view.automation.enabled)
        .map(|stop| format!("Stopped: {}", stop.reason))
}

/// Shown when the engine saved the automation without its stop condition.
pub(super) const TOO_OLD: &str =
    "This computer’s Halterio is too old for stop conditions. Update it, then save again.";

/// The stop condition the page sent and the engine left out of its reply:
/// an engine older than IM10 ignores the field without an error.
pub(super) fn dropped_stop_condition(sent: &Automation, saved: &Automation) -> Option<String> {
    match (&sent.stop_when, &saved.stop_when) {
        (Some(text), None) => Some(text.clone()),
        _ => None,
    }
}

/// The switch state an edited (dirty) page takes over from the engine: a
/// stop or a pause turns an automation off while someone edits it, and
/// saving the edit must not turn it back on.
pub(super) fn enabled_to_follow(base: &Automation, current: &Automation) -> Option<bool> {
    (base.enabled != current.enabled).then_some(current.enabled)
}

/// A run row's text: the summary (or error), and the run's notes (a stop,
/// a self-reschedule) on a line of their own.
pub(super) fn run_detail(run: &AutomationRun) -> (Option<String>, Option<String>) {
    let notes = (!run.notes.is_empty()).then(|| run.notes.join(" · "));
    match run.summary.clone().or_else(|| run.error.clone()) {
        Some(text) => (Some(text), notes),
        None => (notes, None),
    }
}

impl AutomationsPage {
    /// Fixtures (`HALTERIO_AUTOMATIONS=stopped|stopped-detail|stopped-history`):
    /// the first automation stopped by its condition.
    pub(super) fn fixture_stopped(&mut self, what: &str, cx: &mut Context<Self>) {
        let Some(view) = self
            .snapshot
            .as_mut()
            .and_then(|s| s.automations.first_mut())
        else {
            return;
        };
        // The fixture's "Done" run, three days ago, judged it done.
        let judged = self.runs.iter_mut().find(|r| r.id == "h3");
        let stop = AutomationStop {
            reason: "all three crates are on their latest versions".into(),
            at: judged
                .as_ref()
                .and_then(|r| r.finished_at)
                .unwrap_or_else(chrono::Utc::now),
            run_id: "h3".into(),
        };
        if let Some(run) = judged {
            run.notes
                .push(format!("Stopped the automation: {}", stop.reason));
        }
        view.automation.enabled = false;
        view.automation.stop_when =
            Some("Every dependency is on its latest version, with no advisories".into());
        view.next_run_at = None;
        view.stopped = Some(stop.clone());
        let id = view.automation.id.clone();
        if what == "stopped" {
            return;
        }
        let runs = std::mem::take(&mut self.runs);
        self.open_automation(&id, cx);
        self.runs = runs;
        self.runs_for = Some(id);
        if what == "stopped-history" {
            self.edit(|d| d.tab = super::editor::DetailTab::History, cx);
        } else {
            self.edit(|d| d.set_more_open(true), cx);
        }
    }

    /// Under the page's Active switch: why it stopped, and Resume.
    pub(super) fn render_stopped_strip(
        &mut self,
        theme: &Theme,
        stop: &AutomationStop,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .mt(px(16.0))
            .px(px(16.0))
            .py(px(12.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.text.opacity(0.03))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(
                icons::icon(icons::AUTOMATION_CHECK)
                    .flex_none()
                    .size(px(16.0))
                    .text_color(theme.success),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(crate::typography::ui_rems(12.5))
                    .child(
                        div()
                            .text_color(theme.text)
                            .child(format!("Stopped: {}", stop.reason)),
                    )
                    .child(
                        div()
                            .mt(px(2.0))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "A run met its stop condition {}. Resume to run it again.",
                                ago(stop.at)
                            )),
                    ),
            )
            .child(
                widgets::text_action(theme, widgets::ActionTone::Filled, "Resume")
                    .id("automation-resume")
                    .flex_none()
                    .on_click(cx.listener(|page, _, _, cx| page.toggle_active(true, cx))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::HarnessId;
    use halterio_proto::automations::template;

    fn automation() -> Automation {
        template("fix-ci", "p", HarnessId::Codex, "UTC").unwrap()
    }

    fn run(summary: Option<&str>, notes: &[&str]) -> AutomationRun {
        let mut run: AutomationRun = serde_json::from_value(serde_json::json!({
            "id": "r",
            "automationId": "a",
            "trigger": {
                "kind": "manual",
                "firedAt": "2026-11-20T10:00:00Z",
                "label": "Run now"
            },
            "status": "settled",
            "createdAt": "2026-11-20T10:00:00Z"
        }))
        .unwrap();
        run.summary = summary.map(str::to_string);
        run.notes = notes.iter().map(|n| n.to_string()).collect();
        run
    }

    #[test]
    fn an_older_engine_dropping_the_condition_is_noticed() {
        let mut sent = automation();
        sent.stop_when = Some("All green".into());
        let mut saved = sent.clone();
        assert_eq!(dropped_stop_condition(&sent, &saved), None);
        saved.stop_when = None;
        assert_eq!(
            dropped_stop_condition(&sent, &saved).as_deref(),
            Some("All green")
        );
        sent.stop_when = None;
        assert_eq!(dropped_stop_condition(&sent, &saved), None);
    }

    #[test]
    fn an_edited_page_follows_a_stop() {
        let mut base = automation();
        base.enabled = true;
        let mut current = base.clone();
        assert_eq!(enabled_to_follow(&base, &current), None);
        current.enabled = false;
        assert_eq!(enabled_to_follow(&base, &current), Some(false));
    }

    #[test]
    fn a_stop_note_gets_its_own_line() {
        let long = "word ".repeat(400);
        let (detail, notes) = run_detail(&run(Some(&long), &["Stopped the automation: done"]));
        assert_eq!(detail.as_deref(), Some(long.as_str()));
        assert_eq!(notes.as_deref(), Some("Stopped the automation: done"));
        // Without a summary the notes are the detail.
        let (detail, notes) = run_detail(&run(None, &["a", "b"]));
        assert_eq!(detail.as_deref(), Some("a · b"));
        assert_eq!(notes, None);
        assert_eq!(run_detail(&run(Some("s"), &[])), (Some("s".into()), None));
    }
}
