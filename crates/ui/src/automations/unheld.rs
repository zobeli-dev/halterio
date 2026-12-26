//! An automation whose agent can't hold its level on the computer that runs
//! it (DAN-120, `halterio_proto::automations::level_plan`): its page says so
//! before it is saved, and offers "Run with Full access". One that already
//! exists shows the same on its page and in the list instead of failing at
//! every run.

use gpui::{AnyElement, Context, div, prelude::*, px};
use halterio_proto::automations::{
    ActionKind, Automation, AutomationView, LevelHost, LevelPlan, LevelSupport, PendingChange,
    RUN_WITH_FULL_ACCESS, SessionLevel, UnheldLevel, UnheldRuns, level_plan, unheld_reason,
};
use halterio_proto::{HarnessId, SandboxLevel, run_errors};

use super::editor::{Draft, harness_label};
use super::{AutomationsPage, message};
use crate::settings::widgets;
use crate::theme::Theme;

/// The list's status for one that waits for the choice.
pub(super) const NEEDS_YOU: &str = "Needs you";

/// The agents that hold a level where the shown automations run. An engine
/// from before DAN-120 doesn't say: Claude Code and Codex, not on Windows.
/// Pure.
pub(super) fn holds(levels: Option<&LevelSupport>, harness: HarnessId, windows: bool) -> bool {
    match levels {
        Some(levels) => levels.holds(harness),
        None => {
            !windows
                && matches!(
                    harness,
                    HarnessId::ClaudeCode | HarnessId::Codex | HarnessId::Mock
                )
        }
    }
}

/// The unheld level of `a` as the form has it. `session` is the messaged
/// session's agent and level. Pure.
fn of_draft(
    a: &Automation,
    levels: &LevelSupport,
    session: Option<(HarnessId, SandboxLevel)>,
) -> Option<UnheldLevel> {
    let (harness, session) = match a.action.kind {
        ActionKind::NewChat => (a.action.harness, None),
        ActionKind::MessageChat => {
            let (harness, level) = session?;
            (harness, Some(SessionLevel { level, held: false }))
        }
    };
    let host = LevelHost {
        holds: levels.holds(harness),
        prefers_full_access: levels.prefers_full_access,
        // Saving makes it the person's.
        own: true,
    };
    match level_plan(a, session, host) {
        LevelPlan::Unheld { level, runs } => Some(UnheldLevel {
            level,
            cause: run_errors::unheld_cause(harness, harness_label(harness), levels.windows),
            runs,
        }),
        _ => None,
    }
}

/// The agents to pick instead: those that hold a level there. Pure.
fn instead(a: &Automation, levels: Option<&LevelSupport>) -> Option<String> {
    let names: Vec<&str> = levels?
        .agents
        .iter()
        .filter(|id| **id != a.action.harness && **id != HarnessId::Mock)
        .map(|id| harness_label(*id))
        .collect();
    (a.action.kind == ActionKind::NewChat && !names.is_empty())
        .then(|| format!("Or pick {}.", names.join(" or ")))
}

/// What the strip says. Pure.
fn strip_text(a: &Automation, unheld: &UnheldLevel, levels: Option<&LevelSupport>) -> String {
    let reason = unheld_reason(a, unheld.level, &unheld.cause);
    match unheld.runs {
        UnheldRuns::NeedsChoice => match instead(a, levels) {
            Some(instead) => format!("{reason} {instead}"),
            None => reason,
        },
        UnheldRuns::Allowed => {
            format!(
                "{}, so it runs with Full access, as you chose.",
                unheld.cause
            )
        }
        UnheldRuns::Settings => format!(
            "{}, so it runs with Full access, as Settings → General → Side chats says.",
            unheld.cause
        ),
    }
}

/// The list row's line under the name while it waits.
pub(super) fn row_line(view: &AutomationView) -> Option<String> {
    waits(view).map(|unheld| unheld.cause.clone())
}

/// The unheld level of an automation that is on and waits for the choice.
pub(super) fn waits(view: &AutomationView) -> Option<&UnheldLevel> {
    view.unheld
        .as_ref()
        .filter(|unheld| unheld.needs_choice() && view.automation.enabled)
}

/// Whether its runs have full access to the computer, chosen as a level or
/// because nothing holds a narrower one.
pub(super) fn has_full_access(view: &AutomationView) -> bool {
    view.automation.action.full_access()
        || view
            .unheld
            .as_ref()
            .is_some_and(|unheld| !unheld.needs_choice())
}

/// The warning on a proposed change: what approving it leads to.
pub(super) fn pending_text(change: &PendingChange) -> Option<String> {
    let unheld = change.unheld.as_ref()?;
    let a = &change.proposed;
    Some(if unheld.needs_choice() {
        format!(
            "{} After you approve it, it waits until you choose “{RUN_WITH_FULL_ACCESS}” on its \
             page.",
            unheld_reason(a, unheld.level, &unheld.cause)
        )
    } else {
        format!("{}, so it runs with Full access.", unheld.cause)
    })
}

impl Draft {
    /// Outside text next to a choice made without it asks again.
    pub(super) fn forget_choice_for(&mut self, outside: bool, had_outside: bool) {
        if outside && !had_outside {
            self.set_allow_full_access(false);
        }
    }
}

impl AutomationsPage {
    fn levels(&self) -> Option<&LevelSupport> {
        self.snapshot.as_ref().and_then(|s| s.levels.as_ref())
    }

    /// Whether `harness` holds a level where the shown automations run.
    pub(super) fn holds_level(&self, harness: HarnessId) -> bool {
        holds(
            self.levels(),
            harness,
            cfg!(windows) && self.target.is_none(),
        )
    }

    /// The unheld level the open automation has: the engine's word for the
    /// saved one, the form's while it is being changed.
    fn open_unheld(&self, cx: &gpui::App) -> Option<(Automation, UnheldLevel, bool)> {
        let d = self.draft.as_ref()?;
        let saved = d
            .id()
            .filter(|_| !d.dirty(cx))
            .and_then(|id| self.view_of(id));
        if let Some(view) = saved {
            return Some((d.base.clone(), view.unheld.clone()?, true));
        }
        let a = d.to_automation(cx).ok()?;
        let session = d.message_chat().and_then(|chat| {
            let state = self.state.read(cx);
            let config = state.chats.iter().find(|c| c.id == chat)?.config.as_ref()?;
            Some((config.harness, config.sandbox))
        });
        let unheld = of_draft(&a, self.levels()?, session)?;
        Some((a, unheld, false))
    }

    /// "Run with Full access", or back to waiting: at once on a saved
    /// automation, with the next Save on one being changed.
    fn choose_full_access(&mut self, allow: bool, cx: &mut Context<Self>) {
        let at_once = self
            .draft
            .as_ref()
            .is_some_and(|d| d.id().is_some() && !d.dirty(cx));
        self.edit(|d| d.set_allow_full_access(allow), cx);
        if at_once {
            self.save_draft(false, cx);
        }
    }

    /// At the top of a saved automation that waits for the choice: it takes
    /// the error's place.
    pub(super) fn render_waiting_strip(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (a, unheld, saved) = self.open_unheld(cx)?;
        (saved && unheld.needs_choice()).then(|| self.unheld_strip(theme, &a, &unheld, cx))
    }

    /// Under the permissions (or the message): what the form's level means.
    pub(super) fn render_unheld(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (a, unheld, saved) = self.open_unheld(cx)?;
        (!saved || !unheld.needs_choice()).then(|| self.unheld_strip(theme, &a, &unheld, cx))
    }

    fn unheld_strip(
        &mut self,
        theme: &Theme,
        a: &Automation,
        unheld: &UnheldLevel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = strip_text(a, unheld, self.levels());
        let button = match unheld.runs {
            UnheldRuns::NeedsChoice => Some((
                "automation-run-full-access",
                RUN_WITH_FULL_ACCESS,
                widgets::ActionTone::Solid,
                true,
            )),
            UnheldRuns::Allowed => Some((
                "automation-stop-full-access",
                "Don’t allow",
                widgets::ActionTone::Quiet,
                false,
            )),
            // Settings is where that one is changed.
            UnheldRuns::Settings => None,
        };
        widgets::warning_strip(theme, text)
            .mt(px(16.0))
            .items_center()
            .child(div().flex_1())
            .when_some(button, |strip, (id, label, tone, allow)| {
                strip.child(
                    widgets::text_action(theme, tone, label)
                        .id(id)
                        .debug_selector(move || id.into())
                        .flex_none()
                        .on_click(
                            cx.listener(move |page, _, _, cx| page.choose_full_access(allow, cx)),
                        ),
                )
            })
            .into_any_element()
    }

    /// An agent without a level on an engine that can't take the choice
    /// (older than DAN-120): only Full access saves there.
    pub(super) fn older_engine_warning(
        &self,
        action: &halterio_proto::automations::Action,
    ) -> Option<String> {
        (self.levels().is_none() && !action.full_access() && !self.holds_level(action.harness))
            .then(|| {
                format!(
                    "{}, so unattended it can only run with Full access.",
                    run_errors::unheld_cause(
                        action.harness,
                        harness_label(action.harness),
                        cfg!(windows) && self.target.is_none(),
                    )
                )
            })
    }

    /// Fixtures (`HALTERIO_AUTOMATIONS=unheld|unheld-detail|unheld-outside|
    /// unheld-allowed|unheld-settings|unheld-new|unheld-message`): this
    /// computer is a Windows one, where no agent holds a level.
    pub(super) fn fixture_unheld(&mut self, what: &str, cx: &mut Context<Self>) {
        let settings = what == "unheld-settings";
        let levels = LevelSupport {
            agents: Vec::new(),
            prefers_full_access: settings,
            windows: true,
        };
        let Some(snapshot) = self.snapshot.as_mut() else {
            return;
        };
        for view in &mut snapshot.automations {
            view.automation.action.allow_full_access = what == "unheld-allowed";
            view.unheld = of_draft(&view.automation, &levels, None);
            if view.unheld.as_ref().is_some_and(UnheldLevel::needs_choice) {
                view.next_run_at = None;
                view.running = 0;
                view.error = view
                    .unheld
                    .as_ref()
                    .map(|u| u.waiting_text(&view.automation));
            }
        }
        for change in &mut snapshot.pending {
            change.proposed.action.sandbox = Some(SandboxLevel::WorkspaceWrite);
            change.unheld = of_draft(&change.proposed, &levels, None);
        }
        snapshot.levels = Some(levels);
        let nth = usize::from(what == "unheld-outside");
        let id = snapshot
            .automations
            .get(nth)
            .map(|v| v.automation.id.clone());
        match what {
            "unheld" => {}
            "unheld-new" => self.open_new(None, cx),
            "unheld-message" => {
                self.fixture_show("message", cx);
                self.add_trigger("webhook", cx);
            }
            _ => {
                if let Some(id) = id {
                    self.open_automation(&id, cx);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "unheld_tests.rs"]
mod tests;
