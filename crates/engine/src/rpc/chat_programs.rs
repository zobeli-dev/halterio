//! A chat's programs over RPC (DAN-113, docs/design/agent-terminals.md):
//! `RunChatProgram`, `WatchChatPrograms`, `ReadChatProgramOutput`,
//! `StopChatProgram`, and the agent's gate `ChatProgramTools`.
//!
//! A program runs a shell command outside any agent sandbox, so the host
//! decides who may start one:
//!
//! - Only for a chat on this computer, with a folder, not archived.
//! - Never for a chat held to a sandbox level ([`EngineRpc::program_refusal`]):
//!   its live or most recent run is held (Read only, or an automation's Can
//!   edit), or Halterio marked it, or its next run is Read only. When that
//!   can't be told, it is refused too.
//! - An agent's calls are pinned to its own chat (`agent_program_call`, from
//!   `agent_gate`): it starts, reads and stops only its session's programs.

use std::collections::HashMap;

use halterio_proto::{Chat, SandboxLevel};

use super::*;
use crate::terminals::{MAX_PROGRAM_COMMAND_BYTES, NewProgram, OutputRead};

/// Most `env` entries a program takes.
const MAX_ENV_ENTRIES: usize = 100;
/// The longest wait a read takes, in milliseconds.
const MAX_TIMEOUT_MS: u64 = 120_000;

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::RUN_CHAT_PROGRAM
            | methods::WATCH_CHAT_PROGRAMS
            | methods::READ_CHAT_PROGRAM_OUTPUT
            | methods::STOP_CHAT_PROGRAM
            | methods::CHAT_PROGRAM_TOOLS
    )
}

/// The ones a controller sends to the chat's host (`forwardable`).
pub(super) fn forwardable(method: &str) -> bool {
    handles(method) && method != methods::CHAT_PROGRAM_TOOLS
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunParams {
    chat_id: String,
    command: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    shell: Option<String>,
    #[serde(default)]
    env: Option<HashMap<String, String>>,
    #[serde(default)]
    cols: Option<u16>,
    #[serde(default)]
    rows: Option<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProgramParams {
    terminal_id: String,
    /// When given, the program must be this chat's (an agent's call always
    /// names its own).
    #[serde(default)]
    chat_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadParams {
    terminal_id: String,
    #[serde(default)]
    chat_id: Option<String>,
    #[serde(default)]
    offset: Option<u64>,
    #[serde(default)]
    wait_for: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

fn failed(message: impl Into<String>) -> RpcError {
    RpcError::Failed(message.into())
}

/// What the agent reads when its session is held to a sandbox level.
fn held_message(level: Option<SandboxLevel>) -> String {
    let what = match level {
        Some(SandboxLevel::ReadOnly) => "This session is Read only",
        Some(SandboxLevel::WorkspaceWrite) => "This session is held to Can edit",
        Some(SandboxLevel::DangerFullAccess) | None => {
            return "Halterio couldn’t tell whether this session runs in a sandbox, so it \
                    doesn’t start programs for it. Start the program with your shell tool \
                    instead."
                .into();
        }
    };
    format!(
        "{what}, and a program would run outside its sandbox, so Halterio’s terminal tools are \
         off here. Start the program with your shell tool instead."
    )
}

/// The agent's own chat on its calls to these methods: required, never
/// another chat or another computer (`agent_gate`). `Ok(false)`: not one
/// of them.
pub(super) fn agent_program_call(
    method: &str,
    params: &mut serde_json::Value,
    origin: Option<&str>,
    here: &str,
) -> Result<bool, RpcError> {
    if !handles(method) {
        return Ok(false);
    }
    let origin = origin.ok_or_else(|| failed(agent_gate::UNKNOWN_SESSION))?;
    let named = |pointer: &str| params.pointer(pointer).and_then(serde_json::Value::as_str);
    if named("/chatId").is_some_and(|chat| chat != origin)
        || named("/targetDeviceId").is_some_and(|device| device != here)
    {
        return Err(failed(
            "An agent can only run, read and stop its own session’s programs",
        ));
    }
    if let Some(map) = params.as_object_mut() {
        map.insert("chatId".into(), serde_json::json!(origin));
        map.remove("targetDeviceId");
    }
    Ok(true)
}

impl EngineRpc {
    pub(super) async fn chat_programs(
        &self,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if let Some(map) = params.as_object_mut() {
            map.remove("targetDeviceId");
            map.remove("agentOrigin");
        }
        match method {
            methods::CHAT_PROGRAM_TOOLS => {
                let p: ChatParams = parse_params(params)?;
                let reply = match self
                    .program_chat(&p.chat_id)
                    .and_then(|chat| self.program_refusal(&chat).map_or(Ok(()), Err))
                {
                    Ok(()) => serde_json::json!({ "available": true }),
                    Err(reason) => serde_json::json!({ "available": false, "reason": reason }),
                };
                RpcReply::value(&reply)
            }
            methods::RUN_CHAT_PROGRAM => {
                let p: RunParams = parse_params(params)?;
                let program = self.run_chat_program(p).await?;
                RpcReply::value(&program)
            }
            methods::WATCH_CHAT_PROGRAMS => {
                let p: ChatParams = parse_params(params)?;
                let rx = self.terminals.watch_programs();
                let chat_id = p.chat_id;
                let stream = futures::stream::unfold(
                    (rx, None::<Vec<halterio_proto::ChatProgram>>),
                    move |(mut rx, last)| {
                        let chat_id = chat_id.clone();
                        async move {
                            loop {
                                if last.is_some() {
                                    rx.changed().await.ok()?;
                                }
                                let mine: Vec<_> = rx
                                    .borrow_and_update()
                                    .iter()
                                    .filter(|program| program.chat_id == chat_id)
                                    .cloned()
                                    .collect();
                                if last.as_ref() == Some(&mine) {
                                    continue;
                                }
                                let value =
                                    serde_json::to_value(halterio_proto::ChatProgramsSnapshot {
                                        programs: mine.clone(),
                                    })
                                    .ok()?;
                                return Some((value, (rx, Some(mine))));
                            }
                        }
                    },
                );
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::READ_CHAT_PROGRAM_OUTPUT => {
                let p: ReadParams = parse_params(params)?;
                self.own_program(&p.terminal_id, p.chat_id.as_deref())?;
                let read = OutputRead {
                    offset: p.offset,
                    wait_for: p.wait_for,
                    timeout: p
                        .timeout_ms
                        .map(|ms| Duration::from_millis(ms.min(MAX_TIMEOUT_MS))),
                };
                let output = self
                    .terminals
                    .read_program_output(&p.terminal_id, read)
                    .await
                    .map_err(|e| failed(e.to_string()))?;
                RpcReply::value(&output)
            }
            methods::STOP_CHAT_PROGRAM => {
                let p: ProgramParams = parse_params(params)?;
                self.own_program(&p.terminal_id, p.chat_id.as_deref())?;
                let terminals = self.terminals.clone();
                let program =
                    tokio::task::spawn_blocking(move || terminals.stop_program(&p.terminal_id))
                        .await
                        .map_err(|e| failed(e.to_string()))?
                        .map_err(|e| failed(e.to_string()))?;
                RpcReply::value(&program)
            }
            _ => Err(RpcError::UnknownMethod(method.to_owned())),
        }
    }

    /// The chat a program may run for: on this computer, with a folder,
    /// not archived. `Err` is the reason, for the agent.
    fn program_chat(&self, chat_id: &str) -> Result<Chat, String> {
        let chat = self
            .workspace
            .chat(chat_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Halterio doesn’t know this session".to_owned())?;
        if chat.device_id != self.doc_host.device_id() {
            return Err("This session runs on another computer; its programs run there".into());
        }
        if chat.archived {
            return Err("This session is archived".into());
        }
        if chat.cwd.as_deref().is_none_or(|cwd| cwd.trim().is_empty()) {
            return Err("This session has no folder to run programs in".into());
        }
        Ok(chat)
    }

    /// Why a program may not start for `chat`: it is held to a sandbox
    /// level. The strictest of what the host knows: the live run's level and
    /// Halterio's marks (`agent_gate::Enforcement`), the most recent run's,
    /// and the chat's own setting for its next run (the person's Read only).
    /// Nothing known at all counts as held.
    fn program_refusal(&self, chat: &Chat) -> Option<String> {
        let enforcement = self.sessions.enforcement();
        let last = self.sessions.last_request(&chat.id);
        let mut levels: Vec<SandboxLevel> = Vec::new();
        levels.extend(enforcement.level_of(&chat.id));
        levels.extend(last.as_ref().and_then(|request| request.enforced_sandbox()));
        match &chat.config {
            Some(config) if config.sandbox == SandboxLevel::ReadOnly => {
                levels.push(SandboxLevel::ReadOnly)
            }
            Some(_) => {}
            None if last.is_none() && levels.is_empty() => return Some(held_message(None)),
            None => {}
        }
        levels
            .into_iter()
            .filter(|level| *level != SandboxLevel::DangerFullAccess)
            .reduce(crate::agent_gate::at_most)
            .map(|level| held_message(Some(level)))
    }

    /// A program call that names a chat reaches only that chat's programs.
    fn own_program(&self, terminal_id: &str, chat_id: Option<&str>) -> Result<(), RpcError> {
        let program = self
            .terminals
            .program(terminal_id)
            .map_err(|_| failed("There’s no program with that terminal id on this computer"))?;
        if chat_id.is_some_and(|chat| chat != program.chat_id) {
            return Err(failed(
                "That program belongs to another session; an agent reads and stops only its \
                 own session’s programs (terminal_list shows them)",
            ));
        }
        Ok(())
    }

    async fn run_chat_program(
        &self,
        p: RunParams,
    ) -> Result<halterio_proto::ChatProgram, RpcError> {
        let command = p.command.trim();
        if command.is_empty() {
            return Err(RpcError::BadParams("say what to run in `command`".into()));
        }
        if command.len() > MAX_PROGRAM_COMMAND_BYTES {
            return Err(RpcError::BadParams(format!(
                "The command is longer than {} KiB; put it in a script in the session's folder \
                 and run that",
                MAX_PROGRAM_COMMAND_BYTES / 1024
            )));
        }
        if command.contains('\0') {
            return Err(RpcError::BadParams(
                "The command can't hold a NUL character".into(),
            ));
        }
        let chat = self.program_chat(&p.chat_id).map_err(failed)?;
        if let Some(refusal) = self.program_refusal(&chat) {
            return Err(failed(refusal));
        }
        let chat_cwd = chat.cwd.clone().unwrap_or_default();
        let base = std::fs::canonicalize(&chat_cwd)
            .map_err(|_| failed(format!("The session's folder {chat_cwd} is unavailable")))?;
        let cwd = match p
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|cwd| !cwd.is_empty())
        {
            None => base.clone(),
            Some(cwd) => {
                let wanted = std::path::Path::new(cwd);
                let joined = if wanted.is_absolute() {
                    wanted.to_path_buf()
                } else {
                    base.join(wanted)
                };
                let resolved = std::fs::canonicalize(&joined)
                    .ok()
                    .filter(|path| path.is_dir())
                    .ok_or_else(|| {
                        failed(format!("There's no folder {cwd} in the session's folder"))
                    })?;
                if !resolved.starts_with(&base) {
                    return Err(failed(format!(
                        "`cwd` must be inside the session's folder ({})",
                        base.display()
                    )));
                }
                resolved
            }
        };

        let mut environment = HashMap::new();
        let env = p.env.unwrap_or_default();
        if env.len() > MAX_ENV_ENTRIES {
            return Err(RpcError::BadParams(format!(
                "`env` takes at most {MAX_ENV_ENTRIES} variables"
            )));
        }
        for (key, value) in env {
            if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
                return Err(RpcError::BadParams(format!(
                    "`env` has a variable Halterio can't set: {key:?}"
                )));
            }
            environment.insert(key, value);
        }
        // Which session started it, for the Servers list; never the agent's
        // to change.
        environment.insert(
            halterio_proto::preview::STARTED_BY_CHAT_ENV.to_owned(),
            chat.id.clone(),
        );
        environment.remove("HALTERIO_PROJECT_ROOT");
        environment.remove("HALTERIO_WORKTREE_PATH");
        if let Some((root, checkout)) = self.program_project_paths(&chat, &chat_cwd).await {
            if checkout != root {
                environment.insert(
                    "HALTERIO_WORKTREE_PATH".to_owned(),
                    checkout.to_string_lossy().into_owned(),
                );
            }
            environment.insert(
                "HALTERIO_PROJECT_ROOT".to_owned(),
                root.to_string_lossy().into_owned(),
            );
        }

        let launch = self
            .terminals
            .program_launch(p.shell.as_deref(), command)
            .map_err(failed)?;
        let new = NewProgram {
            chat_id: chat.id.clone(),
            name: p.name,
            command: command.to_owned(),
            cwd: cwd.to_string_lossy().into_owned(),
            launch,
            environment,
            cols: p.cols.unwrap_or(120),
            rows: p.rows.unwrap_or(30),
        };
        let terminals = self.terminals.clone();
        tokio::task::spawn_blocking(move || terminals.run_program(new))
            .await
            .map_err(|e| failed(e.to_string()))?
            .map_err(|e| failed(e.to_string()))
    }

    /// `(project root, the chat's checkout)` when the chat is in a project,
    /// as Project Actions set `HALTERIO_PROJECT_ROOT` and
    /// `HALTERIO_WORKTREE_PATH`.
    async fn program_project_paths(
        &self,
        chat: &Chat,
        chat_cwd: &str,
    ) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        let space = self
            .workspace
            .space(chat.space_id.as_deref()?)
            .ok()
            .flatten()?;
        let checkout = self
            .repos
            .workspace_checkout(
                std::path::Path::new(&space.path),
                std::path::Path::new(chat_cwd),
            )
            .await?;
        let root = std::fs::canonicalize(&space.path).ok()?;
        Some((root, checkout))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_agents_calls_reach_only_its_own_chat_here() {
        let mut params = json!({ "terminalId": "t1" });
        assert!(
            agent_program_call(
                methods::READ_CHAT_PROGRAM_OUTPUT,
                &mut params,
                Some("c1"),
                "me"
            )
            .unwrap()
        );
        assert_eq!(params["chatId"], "c1");
        let mut other = json!({ "chatId": "c2", "command": "x" });
        assert!(
            agent_program_call(methods::RUN_CHAT_PROGRAM, &mut other, Some("c1"), "me").is_err()
        );
        let mut elsewhere = json!({ "chatId": "c1", "targetDeviceId": "laptop" });
        assert!(
            agent_program_call(methods::STOP_CHAT_PROGRAM, &mut elsewhere, Some("c1"), "me")
                .is_err()
        );
        let mut here = json!({ "chatId": "c1", "targetDeviceId": "me" });
        assert!(
            agent_program_call(methods::WATCH_CHAT_PROGRAMS, &mut here, Some("c1"), "me").unwrap()
        );
        assert!(here.get("targetDeviceId").is_none());
        let mut nobody = json!({ "chatId": "c1" });
        assert!(agent_program_call(methods::CHAT_PROGRAM_TOOLS, &mut nobody, None, "me").is_err());
        let mut unrelated = json!({});
        assert!(!agent_program_call(methods::OPEN_TERMINAL, &mut unrelated, None, "me").unwrap());
    }

    #[test]
    fn a_held_session_is_told_what_to_do_instead() {
        assert!(
            held_message(Some(SandboxLevel::ReadOnly)).starts_with("This session is Read only")
        );
        assert!(
            held_message(Some(SandboxLevel::WorkspaceWrite))
                .starts_with("This session is held to Can edit")
        );
        for level in [None, Some(SandboxLevel::ReadOnly)] {
            assert!(held_message(level).contains("with your shell tool instead"));
        }
    }
}
