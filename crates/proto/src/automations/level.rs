//! What an automation does when its agent can't hold its level on the
//! computer that runs it (DAN-120): Claude Code and Codex on Windows, every
//! other agent anywhere. Nobody watches a run, so a wider one is never a
//! surprise: the person chooses it on the automation
//! ([`Action::allow_full_access`]), or has chosen it in Settings for the
//! schedules they wrote. The engine and the editor share these rules.

use serde::{Deserialize, Serialize};

use super::{Action, ActionKind, Automation, Preflight, Trigger};
use crate::{HarnessId, SandboxLevel, run_errors};

/// The choice's name, on the button and in every text that points to it.
pub const RUN_WITH_FULL_ACCESS: &str = "Run with Full access";

/// How [`UnheldLevel::waiting_text`] starts, for the apps that show an
/// automation's error under their own word for it.
pub const NEEDS_YOUR_CHOICE: &str = "Needs your choice";

/// Which agents hold a level on the computer an automation runs on, sent
/// with its automations. An engine from before DAN-120 sends none.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelSupport {
    /// The agents that hold Read only and Can edit there.
    #[serde(default)]
    pub agents: Vec<HarnessId>,
    /// Settings there run an unheld level with Full access (`unheldAccess`).
    #[serde(default)]
    pub prefers_full_access: bool,
    #[serde(default)]
    pub windows: bool,
}

impl LevelSupport {
    pub fn holds(&self, harness: HarnessId) -> bool {
        self.agents.contains(&harness)
    }
}

/// The session a `message_chat` automation messages: its own agent's level,
/// and whether the host holds it there (`agent_gate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionLevel {
    pub level: SandboxLevel,
    pub held: bool,
}

/// What the rules need to know about the agent and the person's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelHost {
    /// The agent holds a level on this computer.
    pub holds: bool,
    /// Settings run an unheld level with Full access.
    pub prefers_full_access: bool,
    /// The person wrote the automation as it is; an agent's proposal they
    /// approved isn't theirs in this sense.
    pub own: bool,
}

/// What an automation with an unheld level does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnheldRuns {
    /// Nothing, until the person chooses Full access on it.
    NeedsChoice,
    /// It runs with Full access: chosen on the automation.
    Allowed,
    /// It runs with Full access: chosen in Settings.
    Settings,
}

/// How an automation's runs are held on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelPlan {
    /// At the level it names (or that its session has).
    AsSet,
    /// Nothing holds `level` here.
    Unheld {
        level: SandboxLevel,
        runs: UnheldRuns,
    },
    /// The session it messages is held to a level by the host, which its
    /// agent can't hold. No choice on this automation widens that session.
    HeldSession { level: SandboxLevel },
}

/// An unheld level as the page shows it ([`super::AutomationView::unheld`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnheldLevel {
    pub level: SandboxLevel,
    /// Why the agent can't hold it ([`run_errors::unheld_cause`]).
    pub cause: String,
    pub runs: UnheldRuns,
}

impl Action {
    /// Whether the person let unheld runs have Full access, or asked for
    /// Full access itself.
    pub fn accepts_full_access(&self) -> bool {
        self.allow_full_access || self.full_access()
    }
}

impl Automation {
    /// Whether runs carry text from outside the person's own setup: a pull
    /// request, a push, an issue, a folder's file names, a webhook's body,
    /// or another automation's result. A schedule or a manual run doesn't.
    pub fn brings_outside_text(&self) -> bool {
        self.triggers
            .iter()
            .any(|t| !matches!(t, Trigger::Schedule(_) | Trigger::Manual))
    }

    /// Whether a choice of Full access on `current` no longer covers this
    /// version of it: it was given while no outside text reached the agent.
    pub fn outgrows_choice(&self, current: &Automation) -> bool {
        self.brings_outside_text() && !current.brings_outside_text()
    }
}

/// How `a`'s runs are held. `session` is the messaged session of a
/// `message_chat` automation.
pub fn level_plan(a: &Automation, session: Option<SessionLevel>, host: LevelHost) -> LevelPlan {
    // A watcher is the session's own agent waiting on its own work: it runs
    // as the session does.
    if host.holds || a.watcher.is_some() {
        return LevelPlan::AsSet;
    }
    let level = match a.action.kind {
        ActionKind::NewChat => {
            let level = a.action.effective_sandbox();
            if level == SandboxLevel::DangerFullAccess {
                return LevelPlan::AsSet;
            }
            level
        }
        ActionKind::MessageChat => {
            let Some(session) = session else {
                return LevelPlan::AsSet;
            };
            if session.held && session.level != SandboxLevel::DangerFullAccess {
                return LevelPlan::HeldSession {
                    level: session.level,
                };
            }
            // Without outside text it is one more turn in the person's own
            // session, where only Read only is held.
            if session.level != SandboxLevel::ReadOnly && !a.brings_outside_text() {
                return LevelPlan::AsSet;
            }
            session.level
        }
    };
    // A script's items are whatever it fetched, so they count as outside
    // text for a choice that was made without this automation in view.
    let scripted = matches!(a.preflight, Some(Preflight::Script { .. }));
    let runs = if a.action.allow_full_access {
        UnheldRuns::Allowed
    } else if host.prefers_full_access && host.own && !a.brings_outside_text() && !scripted {
        UnheldRuns::Settings
    } else {
        UnheldRuns::NeedsChoice
    };
    LevelPlan::Unheld { level, runs }
}

/// Why an automation can't be held here, and what running it means.
pub fn unheld_reason(a: &Automation, level: SandboxLevel, cause: &str) -> String {
    let what = match (a.action.kind, level) {
        (_, SandboxLevel::DangerFullAccess) => "nothing holds what its runs can do".to_string(),
        (ActionKind::NewChat, level) => {
            format!(
                "its runs can’t be held to {}",
                run_errors::level_mode(level)
            )
        }
        (ActionKind::MessageChat, level) => format!(
            "the session it messages can’t be held to {}",
            run_errors::level_mode(level)
        ),
    };
    let steer = if a.brings_outside_text() {
        ", and text its triggers bring in could steer the agent"
    } else {
        ""
    };
    format!("{cause}, so {what}. A run would have full access to this computer{steer}.")
}

impl UnheldLevel {
    pub fn needs_choice(&self) -> bool {
        self.runs == UnheldRuns::NeedsChoice
    }

    /// The state an app without the choice shows for `a`.
    pub fn waiting_text(&self, a: &Automation) -> String {
        format!(
            "{NEEDS_YOUR_CHOICE}. {} It doesn’t run until you choose “{RUN_WITH_FULL_ACCESS}” on \
             its page in Halterio.",
            unheld_reason(a, self.level, &self.cause)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::Watcher;

    fn automation(value: serde_json::Value) -> Automation {
        serde_json::from_value(value).unwrap()
    }

    fn schedule() -> serde_json::Value {
        serde_json::json!({ "kind": "schedule", "preset": "daily", "time": "09:00", "tz": "UTC" })
    }

    fn new_chat(triggers: serde_json::Value) -> Automation {
        automation(serde_json::json!({
            "name": "a", "projectId": "p", "triggers": triggers,
            "action": { "harness": "claude-code", "prompt": "p" },
        }))
    }

    fn message(triggers: serde_json::Value) -> Automation {
        let mut a = new_chat(triggers);
        a.action.kind = ActionKind::MessageChat;
        a.action.chat = Some("c".into());
        a
    }

    const UNHELD: LevelHost = LevelHost {
        holds: false,
        prefers_full_access: false,
        own: true,
    };
    const PREFERS: LevelHost = LevelHost {
        prefers_full_access: true,
        ..UNHELD
    };

    fn runs(a: &Automation, session: Option<SessionLevel>, host: LevelHost) -> Option<UnheldRuns> {
        match level_plan(a, session, host) {
            LevelPlan::Unheld { runs, .. } => Some(runs),
            _ => None,
        }
    }

    fn outside() -> Vec<serde_json::Value> {
        vec![
            serde_json::json!({ "kind": "pr", "events": ["opened"] }),
            serde_json::json!({ "kind": "git", "events": ["branch_updated"] }),
            serde_json::json!({ "kind": "linear" }),
            serde_json::json!({ "kind": "folder", "path": "~/in" }),
            serde_json::json!({ "kind": "automation", "automationId": "aut_1" }),
            serde_json::json!({ "kind": "manual", "webhook": { "hookId": "hook_1" } }),
        ]
    }

    #[test]
    fn an_agent_that_holds_its_level_runs_as_set() {
        let holds = LevelHost {
            holds: true,
            ..PREFERS
        };
        assert_eq!(
            level_plan(&new_chat(serde_json::json!([schedule()])), None, holds),
            LevelPlan::AsSet
        );
    }

    #[test]
    fn an_unheld_level_waits_for_a_choice_the_person_makes() {
        let mut a = new_chat(serde_json::json!([schedule()]));
        assert_eq!(
            level_plan(&a, None, UNHELD),
            LevelPlan::Unheld {
                level: SandboxLevel::WorkspaceWrite,
                runs: UnheldRuns::NeedsChoice
            }
        );
        assert_eq!(runs(&a, None, PREFERS), Some(UnheldRuns::Settings));
        a.action.allow_full_access = true;
        assert_eq!(runs(&a, None, UNHELD), Some(UnheldRuns::Allowed));
        a.action.allow_full_access = false;
        a.action.sandbox = Some(SandboxLevel::DangerFullAccess);
        assert_eq!(level_plan(&a, None, UNHELD), LevelPlan::AsSet);
    }

    /// Settings chose for the person's own schedules, never for outside
    /// text, a script's findings, or what an agent wrote.
    #[test]
    fn settings_never_widen_outside_text() {
        for trigger in outside() {
            // Next to a schedule too: any of the triggers may fire.
            let mut a = new_chat(serde_json::json!([schedule(), trigger]));
            assert!(a.brings_outside_text(), "{:?}", a.triggers);
            assert_eq!(runs(&a, None, PREFERS), Some(UnheldRuns::NeedsChoice));
            a.action.allow_full_access = true;
            assert_eq!(runs(&a, None, PREFERS), Some(UnheldRuns::Allowed));
            let m = message(serde_json::json!([a.triggers[1].clone()]));
            for level in [
                SandboxLevel::ReadOnly,
                SandboxLevel::WorkspaceWrite,
                SandboxLevel::DangerFullAccess,
            ] {
                let session = Some(SessionLevel { level, held: false });
                assert_eq!(runs(&m, session, PREFERS), Some(UnheldRuns::NeedsChoice));
            }
        }
        let mut a = new_chat(serde_json::json!([schedule()]));
        let agent_wrote = LevelHost {
            own: false,
            ..PREFERS
        };
        assert_eq!(runs(&a, None, agent_wrote), Some(UnheldRuns::NeedsChoice));
        a.preflight = Some(
            serde_json::from_value(serde_json::json!({ "kind": "script", "command": "x" }))
                .unwrap(),
        );
        assert_eq!(runs(&a, None, PREFERS), Some(UnheldRuns::NeedsChoice));
    }

    #[test]
    fn a_scheduled_message_only_asks_for_a_read_only_session() {
        let a = message(serde_json::json!([schedule()]));
        let at = |level| Some(SessionLevel { level, held: false });
        assert_eq!(
            runs(&a, at(SandboxLevel::ReadOnly), UNHELD),
            Some(UnheldRuns::NeedsChoice)
        );
        assert_eq!(runs(&a, at(SandboxLevel::WorkspaceWrite), UNHELD), None);
        assert_eq!(runs(&a, at(SandboxLevel::DangerFullAccess), UNHELD), None);
    }

    #[test]
    fn a_held_session_is_never_widened_by_an_automation() {
        let mut a = message(serde_json::json!([schedule()]));
        a.action.allow_full_access = true;
        let held = Some(SessionLevel {
            level: SandboxLevel::WorkspaceWrite,
            held: true,
        });
        assert_eq!(
            level_plan(&a, held, PREFERS),
            LevelPlan::HeldSession {
                level: SandboxLevel::WorkspaceWrite
            }
        );
    }

    #[test]
    fn a_watcher_runs_as_its_session_does() {
        let mut a = message(serde_json::json!([outside()[0]]));
        a.watcher = Some(
            serde_json::from_value::<Watcher>(serde_json::json!({
                "on": "CI", "expiresAt": "2026-12-23T00:00:00Z"
            }))
            .unwrap(),
        );
        let ro = Some(SessionLevel {
            level: SandboxLevel::ReadOnly,
            held: false,
        });
        assert_eq!(level_plan(&a, ro, UNHELD), LevelPlan::AsSet);
    }

    #[test]
    fn a_choice_made_for_a_schedule_doesnt_cover_outside_text() {
        let scheduled = new_chat(serde_json::json!([schedule()]));
        let event = new_chat(serde_json::json!([outside()[0]]));
        assert!(event.outgrows_choice(&scheduled));
        assert!(!event.outgrows_choice(&event));
        assert!(!scheduled.outgrows_choice(&event));
    }

    /// Definitions and snapshots from before the choice keep loading, and a
    /// definition without it is written as before.
    #[test]
    fn older_definitions_load_without_the_choice() {
        let a = new_chat(serde_json::json!([schedule()]));
        assert!(!a.action.allow_full_access);
        let json = serde_json::to_value(&a).unwrap();
        assert!(json["action"].get("allowFullAccess").is_none());
        let snapshot: crate::automations::AutomationsSnapshot =
            serde_json::from_value(serde_json::json!({
                "automations": [{ "automation": json }], "pending": [],
            }))
            .unwrap();
        assert_eq!(snapshot.levels, None);
        assert_eq!(snapshot.automations[0].unheld, None);
    }

    #[test]
    fn the_reason_says_what_a_run_could_do() {
        let a = new_chat(serde_json::json!([outside()[0]]));
        let unheld = UnheldLevel {
            level: SandboxLevel::WorkspaceWrite,
            cause: run_errors::unheld_cause(HarnessId::ClaudeCode, "Claude Code", true),
            runs: UnheldRuns::NeedsChoice,
        };
        assert_eq!(
            unheld.waiting_text(&a),
            "Needs your choice. Claude Code’s sandbox doesn’t run on Windows, so its runs can’t \
             be held to Can edit. A run would have full access to this computer, and text its \
             triggers bring in could steer the agent. It doesn’t run until you choose “Run with \
             Full access” on its page in Halterio."
        );
    }
}
