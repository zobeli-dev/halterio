//! What an agent's calls may do here (security audit 2026-12-05).
//!
//! Every call from an agent's token ([`halterio_rpc::Caller::Agent`], held
//! to the MCP server's methods by `halterio_rpc::agent_scope`) passes this
//! gate before it is handled or forwarded:
//!
//! - Reaching another computer at all (a transcript, a run, an automation)
//!   needs Mesh on (AG-8, AG-6), as starting work there already did.
//! - Only the automation whose run is the calling chat gets its memory
//!   written (AG-6).
//! - A bug sees and proposes only its own outcome, asks another bug only in
//!   its own name, and starts no crew once its week's turns are spent
//!   (H20, H22; `rpc/hive_outcome.rs`).
//! - An agent asks the person with a dialog only in its own chat, and never
//!   answers one (`rpc/agent_dialogs.rs`).
//! - A chat whose run is held to Read only or Can edit (`crate::agent_gate`)
//!   stays held through Halterio's tools (AG-1 / LO-1): a chat it starts
//!   gets at most its level, in its own folder, and runs held; it messages,
//!   answers and stops only chats it started (its tree); it can't reach other
//!   computers or Cloud computers, run automations, or use Computer Use.
//!   It does read, and an automation set to review posts its one review on,
//!   its own pull request through `PullRequestTool` (review F2-2), which
//!   picks the pull request from the session itself.
//! - A chat with Full access that asks for a Read only one gives it nothing
//!   new, so the new chat may run with Full access where its agent can't
//!   hold Read only, and says so (DAN-120, `sessions/unheld.rs`).
//!
//! The calling chat is the one the engine stamped on the agent's MCP server
//! (`agentOrigin.chatId`); a call that should name it and doesn't is refused.

use super::*;

use crate::agent_gate::{at_most, within};
use halterio_proto::SandboxLevel;

pub(super) const HELD_ELSEWHERE: &str =
    "A Read only or Can edit session can’t reach your other computers or Cloud computers";
pub(super) const HELD_OUTSIDE: &str =
    "A Read only or Can edit session can only message, answer, stop or archive the sessions it started";
pub(super) const HELD_REFUSED: &str =
    "A Read only or Can edit session can’t run automations or use Computer Use";
pub(super) const UNKNOWN_SESSION: &str =
    "Halterio couldn’t tell which session asked, so it didn’t do it";
pub(super) const MESH_OFF: &str =
    "Agents can’t reach your other computers: Mesh is off in Settings → Devices.";
pub(super) const OWN_MEMORY: &str =
    "An agent can only change the memory of the automation it runs for";
pub(super) const HELD_OTHER_AGENT: &str =
    "A Read only or Can edit session can only start and run sessions on its own agent";
pub(super) const HELD_CREW: &str =
    "A Read only or Can edit session can’t take sessions into a crew or let them go";
pub(super) const OWN_SANDBOX: &str = "An agent can only use its own session’s sandbox";

/// The `sandbox_*` tools' methods: an agent reaches only its own session's
/// sandbox (review finding 4, as `PullRequestTool` picks its session).
fn is_sandbox_tool(method: &str) -> bool {
    matches!(
        method,
        methods::CLOUD_SANDBOX_TOOLS
            | methods::CLOUD_SANDBOX_RUN
            | methods::CLOUD_SANDBOX_RUNS
            | methods::CLOUD_SANDBOX_OUTPUT
            | methods::CLOUD_SANDBOX_STOP_RUN
            | methods::CLOUD_SANDBOX_EXPOSE
            | methods::CLOUD_SANDBOX_RELEASE
    )
}

/// How far up a tree the gate looks for the calling chat.
const MAX_TREE_DEPTH: usize = 32;

fn is_computer_use(method: &str) -> bool {
    matches!(
        method,
        methods::COMPUTER_USE_SCREENSHOT
            | methods::COMPUTER_USE_ACTION
            | methods::COMPUTER_USE_APPS
            | methods::COMPUTER_USE_APP_STATE
            | methods::COMPUTER_USE_APP_ACTION
            | methods::COMPUTER_USE_DESKTOP
    )
}

fn str_at<'a>(params: &'a serde_json::Value, pointer: &str) -> Option<&'a str> {
    params.pointer(pointer).and_then(serde_json::Value::as_str)
}

impl EngineRpc {
    pub(super) fn agent_gate(
        &self,
        method: &str,
        params: &mut serde_json::Value,
    ) -> Result<(), RpcError> {
        if halterio_rpc::caller() != halterio_rpc::Caller::Agent {
            return Ok(());
        }
        let here = self.doc_host.device_id().to_owned();
        let origin = str_at(params, "/agentOrigin/chatId").map(str::to_owned);
        let creates = method == methods::MUTATE && str_at(params, "/op") == Some("createChat");
        let needs_origin = creates
            || is_computer_use(method)
            || matches!(
                method,
                methods::QUEUE_COMMAND
                    | methods::QUEUE_MESSAGE
                    | methods::RUN_AUTOMATION
                    | methods::REMOVE_CHAT_WORKTREE
                    // The engine picks the pull request from the session
                    // (review F2-2), so it must know which.
                    | methods::PULL_REQUEST_TOOL
            )
            || is_sandbox_tool(method);
        if needs_origin && origin.is_none() {
            return Err(RpcError::Failed(UNKNOWN_SESSION.into()));
        }
        // A program is its session's (DAN-113): the caller's own chat, here.
        if super::chat_programs::agent_program_call(method, params, origin.as_deref(), &here)? {
            return Ok(());
        }
        // A sandbox is its session's: the chat is the caller's own, here,
        // whatever the call names.
        if is_sandbox_tool(method)
            && let Some(origin) = &origin
        {
            if str_at(params, "/chatId").is_some_and(|chat| chat != origin)
                || str_at(params, "/targetDeviceId").is_some_and(|device| device != here)
            {
                return Err(RpcError::Failed(OWN_SANDBOX.into()));
            }
            if let Some(map) = params.as_object_mut() {
                map.insert("chatId".into(), serde_json::json!(origin));
            }
            return Ok(());
        }
        // It asks the person in the session it runs in, whatever the call
        // names, held or not: asking changes nothing.
        if super::agent_dialogs::is_agent_tool(method) {
            let Some(origin) = &origin else {
                return Err(RpcError::Failed(UNKNOWN_SESSION.into()));
            };
            if str_at(params, "/chatId").is_some_and(|chat| chat != origin) {
                return Err(RpcError::Failed(super::agent_dialogs::OWN_CHAT.into()));
            }
            return Ok(());
        }
        if super::hive_outcome::is_bug_tool(method) {
            return self.own_bug_only(method, params, origin.as_deref());
        }
        if creates {
            self.crew_over_budget(params)?;
        }
        if method == methods::SET_AUTOMATION_MEMORY {
            self.own_automation_memory(params, &here, origin.as_deref())?;
        }
        let elsewhere = self.agent_target(method, params).filter(|device| *device != here);
        let enforcement = self.sessions.enforcement();
        // A held run that arranges a later turn in its own chat (a watcher's
        // wake, a goal's next turn) keeps that chat held after the run ends,
        // also across restarts (review F1-5, F2-15). Only then: a chat that
        // was merely held while a run was live isn't marked.
        if matches!(method, methods::START_WATCHER | methods::GOAL)
            && let Some(chat) = str_at(params, "/chatId")
            && let Some(level) = enforcement.level_of(chat)
        {
            enforcement.hold(chat, level);
        }
        // A crew change moves a session into (or out of) a held agent's
        // tree, so a held bug can't make one (F1-11). The bug is the caller.
        if method == methods::MUTATE
            && matches!(str_at(params, "/op"), Some("adoptIntoCrew" | "releaseFromCrew"))
            && [origin.as_deref(), str_at(params, "/bugChatId")]
                .into_iter()
                .flatten()
                .any(|chat| enforcement.level_of(chat).is_some())
        {
            return Err(RpcError::Failed(HELD_CREW.into()));
        }
        let level = origin.as_deref().and_then(|chat| enforcement.level_of(chat));
        let Some((origin, level)) = origin.clone().zip(level) else {
            if let Some(device) = elsewhere
                && !halterio_proto::is_cloud_device(&device, "")
                && !self.workspace.mesh_settings().agents
            {
                return Err(RpcError::Failed(MESH_OFF.into()));
            }
            if creates && let Some(origin) = &origin {
                self.let_child_have_full_access(origin, params, &here);
            }
            return Ok(());
        };
        // Held: this computer only, Mesh or not.
        let other_device = creates
            && (params.get("cloud").and_then(serde_json::Value::as_bool) == Some(true)
                || str_at(params, "/deviceId").is_some_and(|device| device != here));
        if elsewhere.is_some() || other_device || method == methods::RESOLVE_CLOUD_COMPUTER {
            return Err(RpcError::Failed(HELD_ELSEWHERE.into()));
        }
        if method == methods::RUN_AUTOMATION || is_computer_use(method) {
            return Err(RpcError::Failed(HELD_REFUSED.into()));
        }
        let folder = enforcement.folder_of(&origin);
        // Can edit writes only in its own folder: a chat it starts anywhere
        // else may only read.
        let scoped = |path: Option<&str>| match (level, path, folder.as_deref()) {
            (SandboxLevel::WorkspaceWrite, Some(path), Some(folder)) if within(path, folder) => {
                SandboxLevel::WorkspaceWrite
            }
            _ => SandboxLevel::ReadOnly,
        };
        if creates {
            let chat_id = str_at(params, "/chatId")
                .ok_or_else(|| RpcError::BadParams("chatId is required".into()))?
                .to_owned();
            let space_path = str_at(params, "/spaceId")
                .and_then(|space| self.workspace.space(space).ok().flatten())
                .map(|space| space.path);
            let path = str_at(params, "/cwd").map(str::to_owned).or(space_path);
            let held = scoped(path.as_deref());
            // Its own agent only (review F2-1): two agents' sandboxes hold
            // different things (Codex reads the disk offline, Claude is
            // online and can't read secrets), and a child on the other one
            // would join the two.
            let child = params
                .pointer("/config/harness")
                .and_then(|id| serde_json::from_value::<halterio_proto::HarnessId>(id.clone()).ok())
                .unwrap_or_else(|| self.doc_host.default_harness());
            if child != self.doc_host.harness_for(&origin) {
                return Err(RpcError::Failed(HELD_OTHER_AGENT.into()));
            }
            // The child runs held, so its agent must be one that holds a
            // sandbox (F1-1): the same rule the run path applies.
            if let Ok(harness) = self.registry.resolve(child)
                && let Some(refusal) = crate::sessions::unheld_child_refusal(
                    held,
                    harness.as_ref(),
                    &self.registry.holding_names(child),
                )
            {
                return Err(RpcError::Failed(refusal));
            }
            clamp_sandbox(params, "/config/sandbox", held);
            enforcement.mark(&chat_id, held, &origin);
            return Ok(());
        }
        if matches!(
            method,
            methods::QUEUE_COMMAND | methods::QUEUE_MESSAGE | methods::REMOVE_CHAT_WORKTREE
        ) {
            let target = str_at(params, "/chatId")
                .ok_or_else(|| RpcError::BadParams("chatId is required".into()))?;
            if !self.in_agent_tree(&origin, target) {
                return Err(RpcError::Failed(HELD_OUTSIDE.into()));
            }
            let target = target.to_owned();
            let run = str_at(params, "/command/kind") == Some("run");
            let path = if run {
                str_at(params, "/command/request/worktree/repoPath")
                    .or_else(|| str_at(params, "/command/request/cwd"))
                    .map(str::to_owned)
            } else {
                self.workspace.chat(&target).ok().flatten().and_then(|chat| chat.cwd)
            };
            let mut held = scoped(path.as_deref());
            if let Some(mark) = enforcement.level_of(&target) {
                held = at_most(held, mark);
            }
            if run {
                // A run names its agent, or takes its chat's: either way the
                // held chat's own (F2-1).
                let agent = params
                    .pointer("/command/request/harness")
                    .and_then(|id| serde_json::from_value::<halterio_proto::HarnessId>(id.clone()).ok())
                    .unwrap_or_else(|| self.doc_host.harness_for(&target));
                if agent != self.doc_host.harness_for(&origin) {
                    return Err(RpcError::Failed(HELD_OTHER_AGENT.into()));
                }
                clamp_sandbox(params, "/command/request/sandbox", held);
            }
            // Every chat a held agent sends a run to runs held (F1-11): one
            // in its tree only by `parentChatId` had no mark. Its own chat
            // is held by its run already (`Enforcement::run_started`).
            let starts_turn = method == methods::QUEUE_MESSAGE
                || matches!(str_at(params, "/command/kind"), Some("run" | "steer"));
            if target != origin && starts_turn {
                enforcement.mark(&target, held, &origin);
            } else if starts_turn {
                // A message to itself runs after this run ends: held too
                // (F1-5, F2-15).
                enforcement.hold(&target, level);
            }
        }
        Ok(())
    }

    /// `origin`, which nothing holds, starts a Read only chat here. When it
    /// has Full access itself, the new chat's first run may have it too if
    /// its agent can't hold Read only: a decision, not a level, so an agent
    /// that does hold it still runs Read only. Any other `origin` leaves the
    /// refusal, and the person its button (DAN-118).
    fn let_child_have_full_access(&self, origin: &str, params: &serde_json::Value, here: &str) {
        let read_only = params
            .pointer("/config/sandbox")
            .and_then(|level| serde_json::from_value::<SandboxLevel>(level.clone()).ok())
            == Some(SandboxLevel::ReadOnly);
        let elsewhere = str_at(params, "/deviceId").is_some_and(|device| device != here)
            || params.get("cloud").and_then(serde_json::Value::as_bool) == Some(true);
        let Some(chat_id) = str_at(params, "/chatId") else {
            return;
        };
        let new = matches!(self.workspace.chat(chat_id), Ok(None));
        if !read_only || elsewhere || !new || !self.has_full_access(origin, here) {
            return;
        }
        self.sessions.unheld_decisions().record(
            chat_id,
            None,
            crate::sessions::Decision::FullAccess {
                asked: SandboxLevel::ReadOnly,
                by: halterio_proto::run_errors::FullAccessBy::Parent,
            },
        );
    }

    /// Whether `chat`'s agent runs with Full access here: its row says so,
    /// and so did the run it is in.
    fn has_full_access(&self, chat: &str, here: &str) -> bool {
        let full = |level: SandboxLevel| level == SandboxLevel::DangerFullAccess;
        self.workspace.chat(chat).ok().flatten().is_some_and(|row| {
            row.device_id == here && row.config.is_some_and(|config| full(config.sandbox))
        }) && self
            .sessions
            .last_request(chat)
            .is_none_or(|request| full(request.sandbox))
    }

    /// The device a call reaches: the one it names, else the host of the
    /// chat a device-addressed call is about.
    fn agent_target(&self, method: &str, params: &serde_json::Value) -> Option<String> {
        if let Some(device) = str_at(params, "/targetDeviceId") {
            return Some(device.to_owned());
        }
        if !forwardable(method) {
            return None;
        }
        let chat_id = str_at(params, "/chatId")?;
        match self.workspace.chat(chat_id).ok().flatten() {
            Some(chat) => Some(chat.device_id),
            None => self.peers.as_ref()?.chat_host(chat_id),
        }
    }

    /// Is `chat` the held chat `origin`, or one it started (directly or
    /// down the line)?
    fn in_agent_tree(&self, origin: &str, chat: &str) -> bool {
        let enforcement = self.sessions.enforcement();
        let mut current = chat.to_owned();
        for _ in 0..MAX_TREE_DEPTH {
            if current == origin {
                return true;
            }
            let up = enforcement.started_by(&current).or_else(|| {
                self.workspace
                    .chat(&current)
                    .ok()
                    .flatten()
                    .and_then(|chat| chat.parent_chat_id)
            });
            match up {
                Some(up) => current = up,
                None => return false,
            }
        }
        false
    }

    /// AG-6: an agent writes only the memory of the automation whose run is
    /// its chat, on this computer.
    fn own_automation_memory(
        &self,
        params: &mut serde_json::Value,
        here: &str,
        origin: Option<&str>,
    ) -> Result<(), RpcError> {
        if str_at(params, "/targetDeviceId").is_some_and(|device| device != here) {
            return Err(RpcError::Failed(OWN_MEMORY.into()));
        }
        let chat = str_at(params, "/chatId")
            .or(origin)
            .ok_or_else(|| RpcError::Failed(OWN_MEMORY.into()))?
            .to_owned();
        let own = self
            .automations
            .as_ref()
            .and_then(|automations| automations.automation_for_chat(&chat))
            .ok_or_else(|| RpcError::Failed("This chat is not an automation run".into()))?;
        if str_at(params, "/id").is_some_and(|id| id != own) {
            return Err(RpcError::Failed(OWN_MEMORY.into()));
        }
        if let Some(map) = params.as_object_mut() {
            map.insert("id".into(), serde_json::json!(own));
        }
        Ok(())
    }
}

/// Lower the level at `pointer` to `cap` (a missing one is left to the
/// run, which the chat's mark holds).
fn clamp_sandbox(params: &mut serde_json::Value, pointer: &str, cap: SandboxLevel) {
    let Some(slot) = params.pointer_mut(pointer) else {
        return;
    };
    let level = serde_json::from_value::<SandboxLevel>(slot.clone())
        .unwrap_or(SandboxLevel::DangerFullAccess);
    *slot = serde_json::json!(at_most(level, cap));
}

#[cfg(test)]
#[path = "agent_gate_tests.rs"]
mod tests;
