//! "Calls received" on a webhook automation's Run history (H15): the
//! engine's newest calls, newest first, at most 20. Each line is when, how
//! big, the GitHub event when there was one, and what became of it; a call
//! that ran opens its run's session. Never a body.

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use halterio_proto::automations::{WebhookCall, webhook_of};

use super::{AutomationsPage, ago};
use crate::settings::widgets;
use crate::theme::Theme;

pub(super) const TITLE: &str = "Calls received";
pub(super) const EMPTY: &str = "No calls yet";

/// "2.1 KB", "512 B".
pub(super) fn size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// A call's line: the verdict, then its details.
pub(super) fn words(call: &WebhookCall) -> (String, Vec<String>) {
    let mut details = vec![size(call.bytes)];
    if let Some(event) = &call.event {
        details.push(event.clone());
    }
    (call.verdict.describe(), details)
}

impl AutomationsPage {
    /// The section, for an open automation with a webhook.
    pub(super) fn render_webhook_calls(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = self.draft.as_ref().and_then(|d| d.id())?.to_string();
        let view = self.view_of(&id)?;
        webhook_of(&view.automation.triggers)?;
        let calls = view.webhook_calls.clone();
        let mut card = widgets::section_card(theme).mt(px(0.0));
        if calls.is_empty() {
            card = card.child(
                widgets::card_row(theme, true)
                    .child(div().text_color(theme.text_muted).child(EMPTY)),
            );
        }
        for (ix, call) in calls.iter().enumerate() {
            let (verdict, mut details) = words(call);
            details.push(ago(call.at));
            let run = call
                .run_id
                .as_deref()
                .and_then(|run| self.runs.iter().find(|r| r.id == run))
                .filter(|r| r.chat_id.is_some() && call.verdict.ran())
                .cloned();
            let tone = if call.verdict.ran() {
                theme.text
            } else {
                theme.text_muted
            };
            let row = widgets::card_row(theme, ix == 0)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(widgets::row_title(theme, verdict).text_color(tone))
                        .child(widgets::meta_line(
                            theme,
                            details
                                .into_iter()
                                .map(|d| div().child(d).into_any_element())
                                .collect(),
                        )),
                )
                .when_some(run, |row, run| {
                    row.child(
                        widgets::text_action(theme, widgets::ActionTone::Filled, "Open session")
                            .id(SharedString::from(format!("webhook-call-{ix}")))
                            .on_click(cx.listener(move |page, _, _, cx| page.open_chat(&run, cx))),
                    )
                });
            card = card.child(row);
        }
        Some(
            div()
                .mt(px(26.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(widgets::section_label(theme, TITLE.to_string()))
                .child(card)
                .into_any_element(),
        )
    }
}

impl AutomationsPage {
    /// Fixtures (`HALTERIO_AUTOMATIONS=webhook…`): a signed webhook
    /// automation that messages the bug Checkout, with five calls; `-key`
    /// shows the one-time key box, `-calls` the Run history, `-new` a new
    /// automation's webhook row before it is saved.
    pub(super) fn fixture_webhook(&mut self, what: &str, cx: &mut Context<Self>) {
        use chrono::{TimeDelta, Utc};
        use halterio_proto::automations::{
            ActionKind, AutomationRun, RunStatus, RunTrigger, Trigger, TriggerKind, WebhookTrigger,
            WebhookVerdict,
        };
        if what == "webhook-new" {
            self.open_new(None, cx);
            self.add_trigger("webhook", cx);
            return;
        }
        let Some(mut view) = self
            .snapshot
            .as_ref()
            .and_then(|s| s.automations.first())
            .cloned()
        else {
            return;
        };
        let bug = self
            .state
            .read(cx)
            .sidebar_preferences
            .hive
            .first()
            .map(|b| b.session_id.clone())
            .unwrap_or_else(|| "hive-checkout".into());
        let now = Utc::now();
        let id = "aut_outside".to_string();
        let a = &mut view.automation;
        a.id = id.clone();
        a.name = "Outside calls to Checkout".into();
        a.action.kind = ActionKind::MessageChat;
        a.action.chat = Some(bug);
        a.action.prompt = halterio_proto::hive_outside::OUTSIDE_PROMPT.into();
        a.policy.max_runs_per_hour = halterio_proto::hive_outside::OUTSIDE_RUNS_PER_HOUR;
        a.triggers = vec![
            Trigger::Webhook(WebhookTrigger {
                hook_id: "whk_3f9c2a7e1b4d4e8fa0c6d2b19e7f5a31".into(),
                signed: true,
            }),
            Trigger::Manual,
        ];
        a.stop_when = None;
        a.enabled = true;
        view.next_run_at = None;
        view.error = None;
        view.stopped = None;
        let ran_at = now - TimeDelta::minutes(12);
        let ran = AutomationRun {
            id: "run_outside_1".into(),
            automation_id: id.clone(),
            trigger: RunTrigger {
                kind: TriggerKind::Webhook,
                event_id: Some("webhook:sha256:0".into()),
                scheduled_for: None,
                fired_at: ran_at,
                catch_up: false,
                label: "Webhook call: issue_comment".into(),
            },
            status: RunStatus::Settled,
            skip_reason: None,
            outcome: None,
            summary: Some("Checkout noted the comment and added a line under Needs you.".into()),
            error: None,
            chat_id: Some("hive-checkout".into()),
            branch: None,
            diff_stat: None,
            notes: Vec::new(),
            read: true,
            archived: false,
            created_at: ran_at,
            started_at: Some(ran_at),
            finished_at: Some(ran_at + TimeDelta::minutes(2)),
        };
        view.last_run = Some(ran.clone());
        let call = |minutes: i64,
                    bytes: u64,
                    event: Option<&str>,
                    verdict: WebhookVerdict,
                    run: Option<&str>| WebhookCall {
            at: now - TimeDelta::minutes(minutes),
            bytes,
            event: event.map(str::to_string),
            verdict,
            run_id: run.map(str::to_string),
        };
        view.webhook_calls = vec![
            call(
                3,
                1840,
                Some("issue_comment"),
                WebhookVerdict::Skipped {
                    reason: "hit the hourly run limit".into(),
                },
                Some("run_outside_2"),
            ),
            call(5, 2210, Some("push"), WebhookVerdict::OwnAction, None),
            call(9, 312, None, WebhookVerdict::BadSignature, None),
            call(
                11,
                2150,
                Some("issue_comment"),
                WebhookVerdict::Duplicate,
                None,
            ),
            call(
                12,
                2150,
                Some("issue_comment"),
                WebhookVerdict::Ran,
                Some("run_outside_1"),
            ),
        ];
        for snapshot in [self.snapshot.as_mut(), self.local.as_mut()]
            .into_iter()
            .flatten()
        {
            snapshot.webhooks = true;
            snapshot.automations.insert(0, view.clone());
        }
        self.open_automation(&id, cx);
        self.runs = vec![ran];
        self.runs_for = Some(id);
        match what {
            "webhook-key" => self.fixture_show_webhook_key(
                "6f1d0c9a2b7e4f3a8d5c1e0b9a7f6e5d4c3b2a1908f7e6d5c4b3a29180f7e6d5",
            ),
            "webhook-calls" => self.edit(|d| d.tab = super::editor::DetailTab::History, cx),
            "webhook-rotate" => {
                self.webhook.confirm = Some(super::editor::webhook::Confirm::Rotate)
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::automations::WebhookVerdict;

    #[test]
    fn a_call_reads_in_plain_words() {
        let call = |verdict, event: Option<&str>, bytes| WebhookCall {
            at: chrono::Utc::now(),
            bytes,
            event: event.map(str::to_string),
            verdict,
            run_id: None,
        };
        let cases = [
            (
                call(WebhookVerdict::Ran, Some("issue_comment"), 2150),
                "Ran",
                vec!["2.1 KB", "issue_comment"],
            ),
            (
                call(WebhookVerdict::Duplicate, None, 12),
                "Already received",
                vec!["12 B"],
            ),
            (
                call(WebhookVerdict::BadSignature, None, 12),
                "Refused: the signature doesn’t match",
                vec!["12 B"],
            ),
            (
                call(WebhookVerdict::TooLarge, None, 300 * 1024),
                "Refused: over 256 KB",
                vec!["300.0 KB"],
            ),
            (
                call(WebhookVerdict::OwnAction, Some("push"), 1),
                "Ignored: your own action",
                vec!["1 B", "push"],
            ),
            (
                call(WebhookVerdict::Off, None, 1),
                "Ignored: the automation is off",
                vec!["1 B"],
            ),
            (
                call(
                    WebhookVerdict::Skipped {
                        reason: "hit the hourly run limit".into(),
                    },
                    None,
                    1,
                ),
                "Skipped: hit the hourly run limit",
                vec!["1 B"],
            ),
        ];
        for (call, verdict, details) in cases {
            assert_eq!(
                words(&call),
                (
                    verdict.to_string(),
                    details.iter().map(|d| d.to_string()).collect()
                )
            );
        }
        assert_eq!(size(2 * 1024 * 1024), "2.0 MB");
    }
}
