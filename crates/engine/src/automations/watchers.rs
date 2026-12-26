//! Watchers (DAN-111): an agent asks to be told in its own chat when
//! something happens (CI passes on its pull request, the PR merges, a branch
//! moves, a time comes), and it starts at once, with no approval step.
//!
//! A watcher is an automation with [`Watcher`] set, held to limits that make
//! it no more than the agent could do in its turn anyway:
//! - its one action is a message to the chat that set it, run with that
//!   chat's own settings (no new chat, sandbox, tools, preflight script,
//!   memory or stop condition);
//! - it fires once, then removes itself; unfired, it goes at `expires_at`;
//! - pull request, git and one-time triggers only;
//! - at most [`MAX_WATCHERS_PER_CHAT`] per chat.
//!
//! Recurring or wider automations still go through `create_automation` and
//! the person's approval (automations.md §4.8). The chat shows a watcher in
//! the "Waiting on …" line above the composer (docs/design/waiting.md): the
//! watcher's message ends it as any message does, and Dismiss (or the
//! agent's `waiting_on` `done`) stops the chat's watchers.

use chrono::TimeDelta;
use halterio_proto::automations::{
    Action, ActionKind, CheckoutMode, Delivery, MAX_NAME_CHARS, MAX_WATCHERS_PER_CHAT, NotifyMode,
    Policy, WATCHER_DEFAULT_HOURS, WATCHER_MAX_HOURS, Watcher,
};

use super::template::{EventData, compose_watcher};
use super::*;

/// Bytes of the agent's note a watcher keeps.
pub(crate) const MAX_WATCHER_NOTE_BYTES: usize = 4 * 1024;
/// Triggers one watcher may have.
const MAX_WATCHER_TRIGGERS: usize = 4;

/// An agent's `watch` (`StartWatcher`).
#[derive(Debug, Clone, Default)]
pub struct WatchSpec {
    pub chat_id: String,
    /// Finishes "Waiting on …".
    pub on: String,
    pub link: Option<String>,
    pub triggers: Vec<Trigger>,
    /// What the agent wants to be reminded of when it fires.
    pub note: Option<String>,
    /// Remove it unfired after this many hours.
    pub expires_in_hours: Option<i64>,
}

impl Automations {
    /// Agents' watches that only see something while this machine runs: a
    /// pull request or a branch. One for a time counts as a scheduled run.
    pub fn watching(&self) -> usize {
        if self.is_running() {
            self.polled_watchers()
        } else {
            0
        }
    }

    pub(crate) fn polled_watchers(&self) -> usize {
        self.active()
            .iter()
            .filter(|a| {
                a.watcher.is_some()
                    && a.triggers
                        .iter()
                        .any(|t| matches!(t, Trigger::Pr(_) | Trigger::Git(_)))
            })
            .count()
    }

    /// Start a watcher for `spec.chat_id` right away, and show it in the
    /// chat's "Waiting on …" line.
    pub fn start_watcher(&self, spec: WatchSpec) -> Result<Automation, EngineError> {
        let now = self.now();
        let fail = |m: String| Err(other(m));
        let chat_id = spec.chat_id.trim().to_string();
        let Some(home) = self.inner.host.chat_home(&chat_id) else {
            return fail("A watcher needs a session in a project on this computer".into());
        };
        let report = halterio_doc::WaitingReport::validate(&spec.on, false, spec.link.as_deref())
            .map_err(other)?;
        if spec.triggers.is_empty() {
            return fail("Say what to watch: give at least one trigger".into());
        }
        if spec.triggers.len() > MAX_WATCHER_TRIGGERS {
            return fail(format!(
                "A watcher has at most {MAX_WATCHER_TRIGGERS} triggers"
            ));
        }
        let hours = spec.expires_in_hours.unwrap_or(WATCHER_DEFAULT_HOURS);
        if !(1..=WATCHER_MAX_HOURS).contains(&hours) {
            return fail(format!(
                "expiresInHours is between 1 and {WATCHER_MAX_HOURS}"
            ));
        }
        let expires_at = now + TimeDelta::hours(hours);
        for trigger in &spec.triggers {
            match trigger {
                Trigger::Pr(_) | Trigger::Git(_) => {}
                Trigger::Schedule(s) if s.preset == SchedulePreset::Once => {
                    if s.at.is_some_and(|at| at > expires_at) {
                        return fail(
                            "The one-time trigger is after the watcher expires: raise expiresInHours"
                                .into(),
                        );
                    }
                }
                other_trigger => {
                    return fail(format!(
                        "A watcher takes pr, git and one-time schedule triggers, not {:?}; \
                         for anything recurring, propose an automation with create_automation",
                        other_trigger.kind()
                    ));
                }
            }
        }
        let note = spec.note.unwrap_or_default().trim().to_string();
        if note.len() > MAX_WATCHER_NOTE_BYTES {
            return fail(format!(
                "The note is over {MAX_WATCHER_NOTE_BYTES} bytes: keep it short"
            ));
        }
        let mine = self.inner.store.read(|d| {
            d.automations
                .iter()
                .filter(|a| watches(a, &chat_id))
                .count()
        });
        if mine >= MAX_WATCHERS_PER_CHAT {
            return fail(format!(
                "This session already has {MAX_WATCHERS_PER_CHAT} watchers: dismiss one first"
            ));
        }
        let name: String = format!("Watcher: {}", report.on)
            .chars()
            .take(MAX_NAME_CHARS)
            .collect();
        let automation = Automation {
            id: String::new(),
            name,
            enabled: true,
            project_id: home.project_id,
            triggers: spec.triggers,
            preflight: None,
            action: Action {
                kind: ActionKind::MessageChat,
                chat: Some(chat_id.clone()),
                harness: home.harness,
                model: None,
                reasoning: None,
                // Kept for the page; the message is `compose_watcher`'s.
                prompt: if note.is_empty() {
                    report.on.clone()
                } else {
                    note
                },
                skill: None,
                checkout: CheckoutMode::Local,
                sandbox: None,
                auto_approve: None,
                allow_full_access: false,
            },
            policy: Policy {
                max_concurrent: 1,
                queue_depth: 1,
                ..Policy::default()
            },
            delivery: Delivery {
                // The person sees the reply in the chat itself.
                notify: NotifyMode::Never,
                auto_archive_no_action: false,
            },
            memory: false,
            allow_self_reschedule: false,
            pr_review: false,
            prompt_file: None,
            tools: Vec::new(),
            stop_when: None,
            watcher: Some(Watcher {
                on: report.on.clone(),
                link: report.link.clone(),
                expires_at,
            }),
            created_at: now,
            updated_at: now,
        };
        let saved = self.save(automation, false)?;
        self.inner
            .host
            .show_watcher_line(&chat_id, &report.on, report.link.as_deref());
        tracing::info!(chat = %chat_id, automation = %saved.id, "agent started a watcher");
        Ok(saved)
    }

    /// Stop every watcher of `chat_id` (the person dismissed the line, or
    /// the agent said the wait is over). How many were stopped.
    pub fn end_watchers(&self, chat_id: &str) -> usize {
        let ids: Vec<String> = self.inner.store.read(|d| {
            d.automations
                .iter()
                .filter(|a| watches(a, chat_id))
                .map(|a| a.id.clone())
                .collect()
        });
        ids.iter().filter(|id| self.delete(id).is_ok()).count()
    }

    /// Watchers past their expiry, or whose chat is archived or gone.
    pub(super) fn sweep_watchers(&self, now: DateTime<Utc>) {
        let watchers: Vec<(String, Option<String>, DateTime<Utc>)> = self.inner.store.read(|d| {
            d.automations
                .iter()
                .filter_map(|a| {
                    let w = a.watcher.as_ref()?;
                    Some((a.id.clone(), a.action.chat.clone(), w.expires_at))
                })
                .collect()
        });
        let doomed = watchers.into_iter().filter(|(_, chat, expires_at)| {
            let chat_gone = chat
                .as_deref()
                .and_then(|c| self.inner.host.chat(c))
                .is_none_or(|c| c.archived);
            *expires_at <= now || chat_gone
        });
        for (id, _, _) in doomed {
            if let Err(error) = self.delete(&id) {
                tracing::warn!(automation = %id, %error, "couldn't remove an ended watcher");
            }
        }
    }

    /// A watcher that already fired fires no more: it is removed once its
    /// message is out, and this covers the events in between.
    pub(super) fn watcher_fired(&self, a: &Automation) -> bool {
        a.watcher.is_some()
            && self
                .inner
                .store
                .runs_for(&a.id, 1)
                .is_ok_and(|runs| !runs.is_empty())
    }

    /// Send a watcher's message to its chat, as the chat's own next turn
    /// (or a steer, when it is working). The run is done once sent: the
    /// chat isn't an automation run, and the watcher goes next.
    pub(super) async fn send_watcher(
        &self,
        a: &Automation,
        watcher: &Watcher,
        run: &mut AutomationRun,
        payload: &RunPayload,
        now: DateTime<Utc>,
    ) -> Result<(), String> {
        let chat_id = a.action.chat.clone().unwrap_or_default();
        match self.inner.host.chat(&chat_id) {
            Some(chat) if !chat.archived => {}
            _ => return Err("The session this watcher reports to is archived or gone".into()),
        }
        let note = if a.action.prompt.trim() == watcher.on {
            ""
        } else {
            a.action.prompt.as_str()
        };
        let text = compose_watcher(
            &watcher.on,
            &run.trigger.label,
            note,
            &EventData::from_json(&payload.event),
        );
        let auto_approve = self
            .inner
            .host
            .chat_home(&chat_id)
            .is_some_and(|home| home.auto_approve);
        // Outside text runs at the session's level or asks the person; what
        // Settings say about levels that don't hold isn't about it.
        let unheld = a.brings_outside_text().then_some(Decision::Ask);
        self.inner
            .host
            .send_to_chat(&chat_id, &text, auto_approve, true, unheld)
            .await?;
        run.status = RunStatus::Settled;
        run.outcome = Some(Outcome::Done);
        run.chat_id = Some(chat_id);
        run.started_at = Some(now);
        run.finished_at = Some(now);
        run.read = true;
        Ok(())
    }
}

/// `a` is a watcher reporting to `chat_id`.
fn watches(a: &Automation, chat_id: &str) -> bool {
    a.watcher.is_some() && a.action.chat.as_deref() == Some(chat_id)
}
