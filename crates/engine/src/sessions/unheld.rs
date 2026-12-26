//! A level the agent can't hold on this computer (AG-4, DAN-118, DAN-120):
//! Claude Code and Codex on Windows, the other agents anywhere. The run is
//! refused, never run unrestricted while the screen says otherwise, unless
//! somebody who may chose Full access for it: the person in Settings, the
//! person on its automation, or a parent session that has Full access
//! itself. Then the run says so ([`Widened::notice`]) and its agent is told
//! to stay within what was asked.
//!
//! A session the host holds to its level (`crate::agent_gate`) is never
//! widened, and text from outside is never widened by Settings: whoever
//! starts such a run records [`Decision::Ask`] or, with the automation's own
//! choice, [`Decision::FullAccess`].

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use halterio_harness::Harness;
use halterio_proto::run_errors::{self, FullAccessBy, level_mode};
use halterio_proto::{HarnessId, RunRequest, SandboxLevel};

use super::Inner;
use crate::registry::HarnessRegistry;

/// What was decided about one run before it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Run with Full access where the agent can't hold `asked`.
    FullAccess {
        asked: SandboxLevel,
        by: FullAccessBy,
    },
    /// Settings don't decide this run: a refusal asks the person.
    Ask,
}

/// The decisions waiting for their runs. Kept in memory: one lost to a
/// restart leaves a refusal the person can answer, never a wider run.
#[derive(Clone, Default)]
pub(crate) struct Decisions(Arc<Mutex<HashMap<(String, Option<String>), Decision>>>);

impl Decisions {
    fn map(&self) -> MutexGuard<'_, HashMap<(String, Option<String>), Decision>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Record what holds for `chat`'s run of `message`, or for its next run
    /// (a new chat's first) without one.
    pub(crate) fn record(&self, chat: &str, message: Option<&str>, decision: Decision) {
        self.map()
            .insert((chat.to_owned(), message.map(str::to_owned)), decision);
    }

    fn take(&self, chat: &str, message: &str) -> Option<Decision> {
        let mut map = self.map();
        let own = map.remove(&(chat.to_owned(), Some(message.to_owned())));
        let next = map.remove(&(chat.to_owned(), None));
        own.or(next)
    }
}

/// A run its agent can't hold that runs with Full access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Widened {
    /// What the run was meant to be held to.
    asked: SandboxLevel,
    by: FullAccessBy,
    /// The level its request named, which a second start asks for again.
    named: SandboxLevel,
    /// Opens the reply.
    pub notice: String,
}

impl Widened {
    /// Ends the provider's prompt; the transcript keeps the person's text.
    fn instruction(&self) -> &'static str {
        match self.asked {
            SandboxLevel::ReadOnly => ONLY_READ,
            _ => OWN_FOLDER,
        }
    }

    /// `prompt` as the agent gets it. A command for the agent (`/compact`)
    /// stays one, and a retried run's prompt says it already.
    pub fn instruct(&self, prompt: &mut String) {
        if !crate::hive::is_harness_command(prompt) && !prompt.ends_with(self.instruction()) {
            prompt.push_str("\n\n");
            prompt.push_str(self.instruction());
        }
    }
}

const ONLY_READ: &str = "[Halterio: this session was meant to be Read only, which this computer \
can’t enforce, so you have full access. Only read all the same: don’t create, edit, move or \
delete files, don’t commit or push, and run no command that changes anything.]";
const OWN_FOLDER: &str = "[Halterio: this session was meant to change files only in its working \
folder, which this computer can’t enforce, so you have full access. Keep to that folder all the \
same.]";

/// A level `harness` can't hold on this computer, asked of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UnheldLevel {
    pub level: SandboxLevel,
    /// Why the agent can't hold it ([`unheld_cause`]).
    cause: String,
    /// Held to it by the host (an automation's run, or a chat a held agent
    /// started): never widened, by the person here or by Settings.
    pub held: bool,
}

impl UnheldLevel {
    /// The error the run ends with. `others` are the agents that hold a
    /// level here ([`HarnessRegistry::holding_names`]).
    pub fn refusal(&self, harness: &dyn Harness, others: &[String]) -> String {
        let mode = level_mode(self.level);
        if self.held {
            let instead = match others {
                [] => "Start a new session with Full access to go on. If an automation started \
                       this one, choose “Run with Full access” on the automation."
                    .to_string(),
                names => format!("It needs {}.", names.join(" or ")),
            };
            return format!(
                "{}, and this session is held to {mode}, so it can’t run on {}. {instead}",
                self.cause,
                harness.display_name()
            );
        }
        let others: Vec<&str> = others.iter().map(String::as_str).collect();
        run_errors::level_refused(&self.cause, mode, &others)
    }
}

/// Why `request` can't run on `harness`: it is held to a level
/// ([`RunRequest::enforced_sandbox`]) that the harness doesn't enforce.
pub(super) fn unenforced_refusal(
    request: &RunRequest,
    harness: &dyn Harness,
) -> Option<UnheldLevel> {
    let level = request.enforced_sandbox()?;
    if harness.enforces_sandbox() {
        return None;
    }
    Some(UnheldLevel {
        level,
        cause: unheld_cause(harness),
        held: request
            .env
            .contains_key(halterio_proto::SANDBOX_ENFORCED_ENV),
    })
}

/// What a held agent that asked for a new chat at `level` hears when its
/// agent can't hold one here (`rpc/agent_gate.rs`): what to do instead, so
/// it doesn't ask again.
pub(crate) fn unheld_child_refusal(
    level: SandboxLevel,
    harness: &dyn Harness,
    others: &[String],
) -> Option<String> {
    if level == SandboxLevel::DangerFullAccess || harness.enforces_sandbox() {
        return None;
    }
    let instead = match others {
        [] => String::new(),
        names => format!(" or an agent that holds a level ({})", names.join(" or ")),
    };
    Some(format!(
        "{}, and this session is held to a level, so it can’t start one with {} here. Do the work \
         in this session, and tell the person that starting others needs a session with Full \
         access{instead}. Don’t try again: the answer stays the same.",
        unheld_cause(harness),
        level_mode(level)
    ))
}

pub(crate) fn unheld_cause(harness: &dyn Harness) -> String {
    run_errors::unheld_cause(harness.id(), harness.display_name(), cfg!(windows))
}

/// Whether Settings asks this host to run a level its agent can't hold
/// with Full access (`unheldAccess` in `ui-settings.json`, DAN-118).
pub(crate) fn unheld_falls_back(data_dir: Option<&Path>) -> bool {
    use halterio_proto::run_errors::{UNHELD_ACCESS_SETTING, UNHELD_FULL_ACCESS};
    data_dir
        .and_then(|dir| std::fs::read(dir.join("ui-settings.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|settings| {
            settings
                .get(UNHELD_ACCESS_SETTING)
                .and_then(serde_json::Value::as_str)
                == Some(UNHELD_FULL_ACCESS)
        })
}

/// Give `request` Full access when `decision` or Settings (`prefers`) says
/// so and its agent can't hold what was asked. Never a `marked` chat's run,
/// or one the host holds ([`halterio_proto::SANDBOX_ENFORCED_ENV`]).
pub(super) fn widen(
    request: &mut RunRequest,
    harness: &dyn Harness,
    decision: Option<Decision>,
    marked: bool,
    prefers: bool,
) -> Option<Widened> {
    if marked
        || harness.enforces_sandbox()
        || request
            .env
            .contains_key(halterio_proto::SANDBOX_ENFORCED_ENV)
    {
        return None;
    }
    let (asked, by) = match decision {
        Some(Decision::FullAccess { asked, by }) => (asked, by),
        Some(Decision::Ask) => return None,
        None if prefers => (request.enforced_sandbox()?, FullAccessBy::Settings),
        None => return None,
    };
    let named = std::mem::replace(&mut request.sandbox, SandboxLevel::DangerFullAccess);
    Some(Widened {
        asked,
        by,
        named,
        notice: run_errors::level_fell_back(&unheld_cause(harness), level_mode(asked), by),
    })
}

impl Inner {
    /// [`widen`] this run, before the host's hold on it is worked out, and
    /// let everything that remembers the run's level say Full access: the
    /// live runtime (a later Read only message starts a new one) and, unless
    /// an automation borrowed a session for one message, the chat's row and
    /// last request, so its next sender asks for what ran.
    pub(super) fn widen_unheld(
        &self,
        chat_id: &str,
        run_id: &str,
        message_id: &str,
        idle: bool,
        request: &mut RunRequest,
        harness: &dyn Harness,
    ) -> Option<Widened> {
        let decision = (!idle)
            .then(|| self.decisions.take(chat_id, message_id))
            .flatten();
        let data_dir = self
            .config_data_dir
            .get()
            .cloned()
            .or_else(|| self.data_dir());
        let widened = widen(
            request,
            harness,
            decision,
            self.enforcement.is_marked(chat_id),
            unheld_falls_back(data_dir.as_deref()),
        )?;
        tracing::info!(chat = %chat_id, harness = ?harness.id(), by = ?widened.by,
            "level the agent can't hold: running with Full access");
        if let Some(run) = super::lock(&self.runs)
            .get_mut(chat_id)
            .filter(|run| run.run_id == run_id)
        {
            run.runtime_config.request.sandbox = SandboxLevel::DangerFullAccess;
        }
        if widened.by != FullAccessBy::Automation {
            if let Some(last) = super::lock(&self.last_requests).get_mut(chat_id) {
                last.sandbox = SandboxLevel::DangerFullAccess;
            }
            self.store_chat_level(chat_id, SandboxLevel::DangerFullAccess);
        }
        Some(widened)
    }

    /// The run's start is tried again: its next attempt says the same. It
    /// names the level the first one did, so a session that lent itself to
    /// an automation's message isn't remembered at Full access.
    pub(super) fn widen_again(
        &self,
        chat_id: &str,
        message_id: &str,
        widened: Option<&Widened>,
        retry: &mut RunRequest,
    ) {
        if let Some(widened) = widened {
            let (asked, by) = (widened.asked, widened.by);
            retry.sandbox = widened.named;
            self.decisions.record(
                chat_id,
                Some(message_id),
                Decision::FullAccess { asked, by },
            );
        }
    }
}

impl HarnessRegistry {
    /// The names of the agents that hold a level on this computer, other
    /// than `current`: what a refusal may suggest.
    pub(crate) fn holding_names(&self, current: HarnessId) -> Vec<String> {
        self.holding_levels()
            .into_iter()
            .filter(|(id, _)| *id != current && *id != HarnessId::Mock)
            .map(|(_, name)| name)
            .collect()
    }
}

#[cfg(test)]
#[path = "unheld_tests.rs"]
mod tests;
