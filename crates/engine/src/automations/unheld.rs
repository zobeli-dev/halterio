//! Levels an automation's agent can't hold on this computer (DAN-120).
//!
//! Whether a level holds is the agent's own answer on this computer
//! ([`halterio_harness::Harness::enforces_sandbox`], through
//! [`Host::level_support`]), never a list of agents: Claude Code and Codex
//! hold one on macOS and Linux and not on Windows. What an unheld automation
//! does is `halterio_proto::automations::level_plan`: it waits for the
//! person's "Run with Full access" ([`Action::allow_full_access`]) instead
//! of failing at every run.

use halterio_proto::automations::{
    ActionKind, Automation, LevelHost, LevelPlan, LevelSupport, RUN_WITH_FULL_ACCESS, SessionLevel,
    UnheldLevel, UnheldRuns, level_plan, unheld_reason,
};
use halterio_proto::run_errors::{self, FullAccessBy, level_mode};
use halterio_proto::{HarnessId, SandboxLevel};

use super::{Automations, ChatInfo, harness_name, holds_message_run, truncate};
use crate::sessions::Decision;

/// Why a run skipped: its automation waits for the person's choice.
pub(super) const NEEDS_CHOICE: &str = "it needs your choice to run with Full access";

fn level_host(support: &LevelSupport, harness: HarnessId, own: bool) -> LevelHost {
    LevelHost {
        holds: support.holds(harness),
        prefers_full_access: support.prefers_full_access,
        own,
    }
}

fn cause(support: &LevelSupport, harness: HarnessId) -> String {
    run_errors::unheld_cause(harness, harness_name(harness), support.windows)
}

/// How a `new_chat` automation's runs are held when nobody watches. Only
/// what `own` changes: whether Settings may answer for it.
pub(super) fn unattended_check(a: &Automation, support: &LevelSupport, own: bool) -> LevelPlan {
    level_plan(a, None, level_host(support, a.action.harness, own))
}

/// AG-5: whether a `message_chat` automation may message `chat` unattended,
/// and how. Its run is a turn in that session at the session's own agent and
/// level, which the automation's profile doesn't show; the outside text an
/// event brings must not reach a session that runs unrestricted, unless the
/// person let this automation do that where nothing can hold it. A watcher
/// is the session's own agent waiting on its own work, and a timer brings no
/// outside text.
pub(super) fn message_check(
    a: &Automation,
    chat: &ChatInfo,
    support: &LevelSupport,
    own: bool,
) -> Result<LevelPlan, String> {
    const REACTS: &str = "an automation that reacts to pull requests, pushes, issues, folders, \
                          webhooks or other automations can’t message it unattended: their text \
                          could steer the agent.";
    let Some(harness) = chat.harness else {
        return if holds_message_run(a) {
            Err(format!(
                "This session has no agent settings, so {REACTS} Use a schedule, or let it start \
                 a new session."
            ))
        } else {
            Ok(LevelPlan::AsSet)
        };
    };
    let level = chat.sandbox.unwrap_or(SandboxLevel::ReadOnly);
    let session = SessionLevel {
        level,
        held: chat.held,
    };
    let plan = level_plan(a, Some(session), level_host(support, harness, own));
    match plan {
        LevelPlan::HeldSession { level } => Err(format!(
            "{}, and the session it messages is held to {}, so no automation can run there. Let \
             it start a new session, or message another one.",
            cause(support, harness),
            level_mode(level)
        )),
        // The agent holds a level here, so the person can pick one.
        LevelPlan::AsSet if holds_message_run(a) && level == SandboxLevel::DangerFullAccess => {
            Err(format!(
                "This session runs with Full access, so {REACTS} Use a schedule, or switch the \
                 session to Can edit."
            ))
        }
        plan => Ok(plan),
    }
}

/// What the host does with a run of `plan` (`crate::sessions`): the choice
/// that lets it have Full access. `None` when it runs at its own level.
pub(super) fn decision(plan: LevelPlan) -> Option<Decision> {
    let LevelPlan::Unheld { level, runs } = plan else {
        return None;
    };
    let by = match runs {
        UnheldRuns::NeedsChoice => return None,
        UnheldRuns::Allowed => FullAccessBy::Automation,
        UnheldRuns::Settings => FullAccessBy::Settings,
    };
    (level != SandboxLevel::DangerFullAccess).then_some(Decision::FullAccess { asked: level, by })
}

/// Whether a run of `plan` runs with nothing holding it, as somebody chose.
pub(super) fn runs_unheld(plan: LevelPlan) -> bool {
    matches!(
        plan,
        LevelPlan::Unheld {
            runs: UnheldRuns::Allowed | UnheldRuns::Settings,
            ..
        }
    )
}

/// A proposed version keeps the person's choice on the one they have, and
/// never brings its own. A choice made while no outside text reached the
/// agent doesn't cover a version where it does.
pub(super) fn keep_choice(current: Option<&Automation>, proposed: &mut Automation) {
    proposed.action.allow_full_access = current.is_some_and(|current| {
        current.action.allow_full_access && !proposed.outgrows_choice(current)
    });
}

/// Whether saving `a` needs the editor's second confirmation: it gets Full
/// access it didn't have, or outside text next to a choice made without it.
pub(super) fn needs_confirmation(a: &Automation, existing: Option<&Automation>) -> bool {
    a.action.accepts_full_access()
        && existing.is_none_or(|e| {
            !e.action.accepts_full_access() || (a.action.allow_full_access && a.outgrows_choice(e))
        })
}

impl Automations {
    fn plan_with(
        &self,
        a: &Automation,
        support: &LevelSupport,
        own: bool,
    ) -> Result<LevelPlan, String> {
        match a.action.kind {
            ActionKind::NewChat => Ok(unattended_check(a, support, own)),
            ActionKind::MessageChat => {
                let target = a.action.chat.as_deref().map(str::trim).unwrap_or_default();
                match self.inner.host.chat(target) {
                    Some(chat) => message_check(a, &chat, support, own),
                    // Its own error (`validate`, `start_run`).
                    None => Ok(LevelPlan::AsSet),
                }
            }
        }
    }

    /// How a stored automation runs here now. `Err`: it can't, whatever the
    /// person chooses on it.
    pub(super) fn level_plan(&self, a: &Automation) -> Result<LevelPlan, String> {
        let own = !self.inner.store.state(&a.id).agent_written;
        self.plan_with(a, &self.inner.host.level_support(), own)
    }

    /// [`Self::level_plan`] for one being saved or proposed.
    pub(super) fn check_level(&self, a: &Automation, own: bool) -> Result<LevelPlan, String> {
        self.plan_with(a, &self.inner.host.level_support(), own)
    }

    /// The agent that runs `a`: its own, or the messaged session's.
    fn runs_on(&self, a: &Automation) -> HarnessId {
        match a.action.kind {
            ActionKind::NewChat => a.action.harness,
            ActionKind::MessageChat => a
                .action
                .chat
                .as_deref()
                .and_then(|chat| self.inner.host.chat(chat.trim()))
                .and_then(|chat| chat.harness)
                .unwrap_or(a.action.harness),
        }
    }

    /// The unheld level the page shows for `a`.
    pub(super) fn unheld_level(
        &self,
        a: &Automation,
        support: &LevelSupport,
        own: bool,
    ) -> Option<UnheldLevel> {
        match self.plan_with(a, support, own) {
            Ok(LevelPlan::Unheld { level, runs }) => Some(UnheldLevel {
                level,
                cause: cause(support, self.runs_on(a)),
                runs,
            }),
            _ => None,
        }
    }

    /// Whether `a` waits for the person's choice.
    pub(super) fn needs_choice(&self, a: &Automation) -> Option<UnheldLevel> {
        let own = !self.inner.store.state(&a.id).agent_written;
        self.unheld_level(a, &self.inner.host.level_support(), own)
            .filter(UnheldLevel::needs_choice)
    }

    /// Why a save without the choice is refused, and what to pick instead:
    /// never the agent it has, nor one that can't hold a level here.
    pub(super) fn choice_error(&self, a: &Automation, level: SandboxLevel) -> String {
        let support = self.inner.host.level_support();
        let harness = self.runs_on(a);
        let others: Vec<&str> = support
            .agents
            .iter()
            .filter(|id| **id != harness && **id != HarnessId::Mock)
            .map(|id| harness_name(*id))
            .collect();
        let instead = match (others.as_slice(), a.action.kind) {
            ([], _) => String::new(),
            (names, ActionKind::NewChat) => format!(", or pick {}", names.join(" or ")),
            (names, ActionKind::MessageChat) => {
                format!(", or message a session on {}", names.join(" or "))
            }
        };
        format!(
            "{} Choose “{RUN_WITH_FULL_ACCESS}” to save it{instead}.",
            unheld_reason(a, level, &cause(&support, harness))
        )
    }

    /// Tell the person once about each automation that waits for a choice:
    /// it did run, or would have, and now quietly doesn't.
    pub(super) fn ask_for_choices(&self) {
        let all: Vec<Automation> = self.inner.store.read(|d| d.automations.clone());
        let mut changed = false;
        for a in all {
            let asked = self.inner.store.state(&a.id).choice_asked;
            let waiting = a.enabled.then(|| self.needs_choice(&a)).flatten();
            if waiting.is_some() == asked {
                continue;
            }
            changed = true;
            let _ = self
                .inner
                .store
                .update_state(&a.id, |s| s.choice_asked = waiting.is_some());
            if let Some(unheld) = waiting {
                let body = format!(
                    "Needs your choice: {}. Open Automations to run it with Full access.",
                    truncate(&unheld.cause, 200)
                );
                self.inner.host.notify(&a.name, &body, None);
            }
        }
        // Its session's agent or level changed, not its definition: the
        // repositories and folders watched follow which automations run.
        if changed {
            self.changed();
        }
    }
}
