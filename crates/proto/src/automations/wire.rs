//! How [`Trigger`] and [`RunTrigger`] read and write, so that a build from
//! before a newer trigger kind still parses what a newer engine sends.
//!
//! A client drops a whole snapshot it can't parse (its automations page
//! goes blank), and a Cloud computer or a paired one may run a newer engine
//! than the app looking at it. So the webhook trigger (H15) is written as a
//! Run now trigger with the webhook beside it,
//! `{"kind": "manual", "webhook": {"hookId": …}}`, which an older build
//! reads as Run now (it ignores the field); a webhook run is written as a
//! Run now run with `"webhook": true`. `{"kind": "webhook"}` is read too
//! (what an agent writes).
//!
//! The same holds for [`SkipReason`]: a strict `{"code", "detail"}` enum in
//! v0.8.0, where one unknown code fails a whole run list. A paused bug's
//! skip (H11) is written as `{"code": "preflight", "detail": "the bug it
//! messages is paused", "paused": true}`; an older build reads it as a
//! preflight skip with that sentence and ignores the marker. `{"code":
//! "paused"}` is read too (what the first H11 build wrote).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::{
    AutomationTrigger, FolderTrigger, GitTrigger, LinearTrigger, PrTrigger, RunTrigger,
    ScheduleTrigger, SkipReason, Trigger, TriggerKind, WebhookTrigger,
};

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum TriggerWire {
    Schedule(ScheduleTrigger),
    Git(GitTrigger),
    Pr(PrTrigger),
    Linear(LinearTrigger),
    Folder(FolderTrigger),
    Automation(AutomationTrigger),
    Manual {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        webhook: Option<WebhookTrigger>,
    },
    /// Read only: written as `Manual { webhook }`.
    #[serde(skip_serializing)]
    Webhook(WebhookTrigger),
}

impl From<TriggerWire> for Trigger {
    fn from(wire: TriggerWire) -> Self {
        match wire {
            TriggerWire::Schedule(t) => Trigger::Schedule(t),
            TriggerWire::Git(t) => Trigger::Git(t),
            TriggerWire::Pr(t) => Trigger::Pr(t),
            TriggerWire::Linear(t) => Trigger::Linear(t),
            TriggerWire::Folder(t) => Trigger::Folder(t),
            TriggerWire::Automation(t) => Trigger::Automation(t),
            TriggerWire::Manual { webhook: None } => Trigger::Manual,
            TriggerWire::Manual { webhook: Some(w) } | TriggerWire::Webhook(w) => {
                Trigger::Webhook(w)
            }
        }
    }
}

impl From<Trigger> for TriggerWire {
    fn from(trigger: Trigger) -> Self {
        match trigger {
            Trigger::Schedule(t) => TriggerWire::Schedule(t),
            Trigger::Git(t) => TriggerWire::Git(t),
            Trigger::Pr(t) => TriggerWire::Pr(t),
            Trigger::Linear(t) => TriggerWire::Linear(t),
            Trigger::Folder(t) => TriggerWire::Folder(t),
            Trigger::Automation(t) => TriggerWire::Automation(t),
            Trigger::Manual => TriggerWire::Manual { webhook: None },
            Trigger::Webhook(w) => TriggerWire::Manual { webhook: Some(w) },
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RunTriggerWire {
    kind: TriggerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scheduled_for: Option<DateTime<Utc>>,
    fired_at: DateTime<Utc>,
    #[serde(default)]
    catch_up: bool,
    label: String,
    /// A webhook call's run (written with `kind: "manual"`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    webhook: bool,
}

impl From<RunTriggerWire> for RunTrigger {
    fn from(wire: RunTriggerWire) -> Self {
        RunTrigger {
            kind: if wire.webhook {
                TriggerKind::Webhook
            } else {
                wire.kind
            },
            event_id: wire.event_id,
            scheduled_for: wire.scheduled_for,
            fired_at: wire.fired_at,
            catch_up: wire.catch_up,
            label: wire.label,
        }
    }
}

impl From<RunTrigger> for RunTriggerWire {
    fn from(run: RunTrigger) -> Self {
        let webhook = run.kind == TriggerKind::Webhook;
        RunTriggerWire {
            kind: if webhook {
                TriggerKind::Manual
            } else {
                run.kind
            },
            event_id: run.event_id,
            scheduled_for: run.scheduled_for,
            fired_at: run.fired_at,
            catch_up: run.catch_up,
            label: run.label,
            webhook,
        }
    }
}

/// [`SkipReason`] as v0.8.0 knows it, plus `paused` (read only).
#[derive(Serialize, Deserialize)]
#[serde(tag = "code", content = "detail", rename_all = "snake_case")]
enum SkipCode {
    Missed,
    EngineOffline,
    QueueFull,
    RateLimited,
    PreviousRunning,
    QuietHours,
    Preflight(String),
    PreflightError(String),
    MissingProject,
    Disabled,
    #[serde(skip_serializing)]
    Paused,
}

#[derive(Serialize, Deserialize)]
pub(super) struct SkipReasonWire {
    #[serde(flatten)]
    code: SkipCode,
    /// A paused bug's skip, written as `preflight`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    paused: bool,
}

impl From<SkipReasonWire> for SkipReason {
    fn from(wire: SkipReasonWire) -> Self {
        if wire.paused {
            return SkipReason::Paused;
        }
        match wire.code {
            SkipCode::Missed => SkipReason::Missed,
            SkipCode::EngineOffline => SkipReason::EngineOffline,
            SkipCode::QueueFull => SkipReason::QueueFull,
            SkipCode::RateLimited => SkipReason::RateLimited,
            SkipCode::PreviousRunning => SkipReason::PreviousRunning,
            SkipCode::QuietHours => SkipReason::QuietHours,
            SkipCode::Preflight(reason) => SkipReason::Preflight(reason),
            SkipCode::PreflightError(error) => SkipReason::PreflightError(error),
            SkipCode::MissingProject => SkipReason::MissingProject,
            SkipCode::Disabled => SkipReason::Disabled,
            SkipCode::Paused => SkipReason::Paused,
        }
    }
}

impl From<SkipReason> for SkipReasonWire {
    fn from(reason: SkipReason) -> Self {
        let code = match reason {
            SkipReason::Missed => SkipCode::Missed,
            SkipReason::EngineOffline => SkipCode::EngineOffline,
            SkipReason::QueueFull => SkipCode::QueueFull,
            SkipReason::RateLimited => SkipCode::RateLimited,
            SkipReason::PreviousRunning => SkipCode::PreviousRunning,
            SkipReason::QuietHours => SkipCode::QuietHours,
            SkipReason::Preflight(reason) => SkipCode::Preflight(reason),
            SkipReason::PreflightError(error) => SkipCode::PreflightError(error),
            SkipReason::MissingProject => SkipCode::MissingProject,
            SkipReason::Disabled => SkipCode::Disabled,
            SkipReason::Paused => {
                return SkipReasonWire {
                    code: SkipCode::Preflight(SkipReason::Paused.describe()),
                    paused: true,
                };
            }
        };
        SkipReasonWire {
            code,
            paused: false,
        }
    }
}
