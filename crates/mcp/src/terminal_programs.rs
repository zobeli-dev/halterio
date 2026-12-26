//! Programs (DAN-113, docs/design/agent-terminals.md): tools that start a
//! long-running program (a dev server, `docker compose up`, a watcher) in a
//! terminal tab of the agent's own session, where the person sees it and
//! can stop it, and that read its output. On Windows they replace
//! `Start-Process`, which opens a terminal window outside Halterio for each.
//!
//! Listed only when the session's host says this agent may use them
//! (`ChatProgramTools`: a session on that computer, not held to a sandbox);
//! the host checks again on every call. Claude Code cuts a server's
//! instructions at 4,096 characters, so the guidance lives in the
//! descriptions.

use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use halterio_proto::{ChatProgram, ChatProgramOutput, ChatProgramState, ChatProgramsSnapshot};
use halterio_rpc::methods;
use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const RUN: &str = "terminal_run";
pub(crate) const OUTPUT: &str = "terminal_output";
pub(crate) const STOP: &str = "terminal_stop";
pub(crate) const LIST: &str = "terminal_list";

/// `terminal_run`'s wait when it doesn't say.
const RUN_WAIT_SECS: f64 = 5.0;
/// `terminal_output`'s wait for `wait_for` when it doesn't say.
const OUTPUT_WAIT_SECS: f64 = 30.0;
const MAX_WAIT_SECS: f64 = 120.0;
/// The most output a result carries.
const OUTPUT_CHARS: usize = 16 * 1024;

const RUN_DESCRIPTION: &str = "\
Start a program that keeps running after you start it and that the user should be able to see and \
stop: a dev server, `docker compose up`, a watcher, an app or a test window. It runs in a terminal \
tab of this session inside Halterio, keeps running after your turn ends, and is stopped when the \
session is archived. Use your normal shell tool for commands that finish (builds, tests, installs, \
git).\n\
On Windows never start these with Start-Process, start or wt: each opens a terminal window outside \
Halterio.\n\
- `name`: a short label for its tab, like \"backend\" or \"web\".\n\
- `wait_for`: text that means it's ready (\"Listening on\", \"ready in\"). The call returns as soon \
as it shows, so don't sleep. `wait_secs` is how long to wait (default 5, at most 120); without \
`wait_for` it is how long to collect the first output, so a program that fails at once says so \
here.\n\
- It runs in the user's shell with the PATH your shell tool has (no aliases or shell functions); \
on Windows in the shell chosen in Settings unless `shell` says commandPrompt, powerShell or wsl. \
Keep the command portable or set `shell`.\n\
- One program per call, not `a & b`. `cwd` is a folder inside the session's folder; `env` applies \
to this program only and is never stored or shown.\n\
Read more of its output with terminal_output, stop it with terminal_stop; terminal_list finds them \
again.";

const OUTPUT_DESCRIPTION: &str = "\
Read a program's output as plain text (colours and control codes removed). Without `offset`, its \
last 16 KB; with `offset` (a `nextOffset` from before), up to 64 KB from there. `wait_for` waits \
until that text shows, the program ends or `wait_secs` pass (default 30, at most 120); `wait_secs` \
alone waits for new output. `terminal` is the id terminal_run returned, or the program's name.";

const STOP_DESCRIPTION: &str = "\
Stop a program this session started, and everything it started. Its tab and output stay \
(terminal_output still reads it) until the user closes the tab.";

const LIST_DESCRIPTION: &str = "\
This session's programs: id, name, command, folder, state (running, exited with its exit code, or \
stopped) and age. Use it to find them again, for instance after your context was compacted.";

pub(crate) fn catalog() -> Vec<ToolDef> {
    let terminal = json!({
        "type": "string",
        "description": "The program's terminal id from terminal_run, or its name."
    });
    let wait_secs = json!({
        "type": "number",
        "description": "How long to wait, in seconds (at most 120)."
    });
    vec![
        ToolDef {
            name: RUN,
            description: RUN_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "The command line to run, one program."
                    },
                    "name": {
                        "type": "string",
                        "description": "A short label for its tab, like \"backend\"."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "A folder inside the session's folder (relative to it)."
                    },
                    "shell": {
                        "type": "string",
                        "description": "Windows: commandPrompt, powerShell or wsl. Elsewhere a shell like bash or /bin/sh."
                    },
                    "env": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "Environment for this program only; never stored or shown."
                    },
                    "wait_for": {
                        "type": "string",
                        "description": "Return once this text shows in its output (case-sensitive)."
                    },
                    "wait_secs": wait_secs.clone()
                },
                "required": ["command"]
            }),
        },
        ToolDef {
            name: OUTPUT,
            description: OUTPUT_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "terminal": terminal.clone(),
                    "offset": {
                        "type": "integer",
                        "description": "Read from here: a nextOffset from before."
                    },
                    "wait_for": {
                        "type": "string",
                        "description": "Wait until this text shows (case-sensitive)."
                    },
                    "wait_secs": wait_secs
                },
                "required": ["terminal"]
            }),
        },
        ToolDef {
            name: STOP,
            description: STOP_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": { "terminal": terminal },
                "required": ["terminal"]
            }),
        },
        ToolDef {
            name: LIST,
            description: LIST_DESCRIPTION,
            input_schema: json!({ "type": "object", "properties": {} }),
        },
    ]
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(name, RUN | OUTPUT | STOP | LIST)
}

/// Whether the session's host offers programs to this agent. No chat, or an
/// engine from before programs, offers none.
pub(crate) async fn offered(halterio: &Halterio) -> bool {
    let Some(chat_id) = halterio.origin().chat_id.clone() else {
        return false;
    };
    halterio
        .call(
            methods::CHAT_PROGRAM_TOOLS,
            json!({ "chatId": chat_id, "agentOrigin": halterio.agent_origin() }),
        )
        .await
        .ok()
        .and_then(|reply| reply.get("available").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// An engine that doesn't know the method is older than the app.
fn explain(error: anyhow::Error) -> anyhow::Error {
    if error.to_string().contains("unknown method") {
        anyhow!(
            "Halterio's background service is older than the app and can't run programs yet. Ask \
             the user to restart it (Halterio offers \"Restart background service\" when it's out \
             of date), then try again."
        )
    } else {
        error
    }
}

/// `wait_secs` in milliseconds, between 0 and 120 s.
fn wait_ms(args: &Value, default_secs: f64) -> anyhow::Result<u64> {
    let secs = match args.get("wait_secs") {
        None | Some(Value::Null) => default_secs,
        Some(value) => value
            .as_f64()
            .context("`wait_secs` is a number of seconds")?,
    };
    Ok((secs.clamp(0.0, MAX_WAIT_SECS) * 1000.0).round() as u64)
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// `RunChatProgram`'s params for `terminal_run`'s arguments.
pub(crate) fn run_params(chat_id: &str, args: &Value) -> anyhow::Result<Value> {
    let command = text(args, "command").context("say what to run in `command`")?;
    let env = match args.get("env") {
        None | Some(Value::Null) => None,
        Some(Value::Object(env)) => {
            let mut out = serde_json::Map::new();
            for (key, value) in env {
                let value = match value {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => bail!("`env.{key}` must be a string"),
                };
                out.insert(key.clone(), Value::String(value));
            }
            Some(Value::Object(out))
        }
        Some(_) => bail!("`env` is an object of strings"),
    };
    let mut params = json!({ "chatId": chat_id, "command": command });
    for key in ["name", "cwd", "shell"] {
        if let Some(value) = text(args, key) {
            params[key] = json!(value);
        }
    }
    if let Some(env) = env {
        params["env"] = env;
    }
    Ok(params)
}

/// This session's programs, oldest first.
async fn programs(halterio: &Halterio, chat_id: &str) -> anyhow::Result<Vec<ChatProgram>> {
    let mut watch = halterio
        .subscribe(
            methods::WATCH_CHAT_PROGRAMS,
            json!({ "chatId": chat_id, "agentOrigin": halterio.agent_origin() }),
        )
        .await
        .map_err(explain)?;
    let first = tokio::time::timeout(Duration::from_secs(10), watch.recv())
        .await
        .ok()
        .flatten()
        .context("Halterio didn't list this session's programs")?;
    Ok(serde_json::from_value::<ChatProgramsSnapshot>(first)?.programs)
}

/// The terminal id `terminal` names: one of the session's programs by id,
/// or by name when exactly one has it (a running one, among several).
fn resolve(programs: &[ChatProgram], terminal: &str) -> anyhow::Result<String> {
    if programs.iter().any(|p| p.terminal_id == terminal) {
        return Ok(terminal.to_owned());
    }
    let named: Vec<&ChatProgram> = programs.iter().filter(|p| p.name == terminal).collect();
    let running: Vec<&ChatProgram> = named.iter().copied().filter(|p| p.is_running()).collect();
    match (named.as_slice(), running.as_slice()) {
        ([one], _) | (_, [one]) => Ok(one.terminal_id.clone()),
        ([], _) => bail!(
            "This session has no program {terminal:?}. Its programs: {}",
            listing(programs)
        ),
        _ => bail!(
            "Several of this session's programs are called {terminal:?}; pass one's terminal id: {}",
            listing(&named.into_iter().cloned().collect::<Vec<_>>())
        ),
    }
}

fn listing(programs: &[ChatProgram]) -> String {
    if programs.is_empty() {
        return "none (start one with terminal_run)".into();
    }
    programs
        .iter()
        .map(|p| format!("{} \"{}\" ({})", p.terminal_id, p.name, state_word(p)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn state_word(program: &ChatProgram) -> String {
    match (program.state, program.exit_code) {
        (ChatProgramState::Running, _) => "running".into(),
        (ChatProgramState::Exited, Some(code)) => format!("exited with code {code}"),
        (ChatProgramState::Exited, None) => "exited".into(),
        (ChatProgramState::Stopped, _) => "stopped".into(),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// "45s", "12m", "3h 5m".
fn age(since_ms: u64, now_ms: u64) -> String {
    let secs = now_ms.saturating_sub(since_ms) / 1000;
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}

/// A program as the agent reads it.
fn program_value(program: &ChatProgram) -> Value {
    let mut value = json!({
        "terminal": program.terminal_id,
        "name": program.name,
        "command": program.command,
        "cwd": program.cwd,
        "shell": program.shell,
        "state": program.state,
        "age": age(program.started_at, now_ms()),
    });
    if let Some(code) = program.exit_code {
        value["exitCode"] = json!(code);
    }
    value
}

/// The end of the output, at most [`OUTPUT_CHARS`].
fn cut_output(output: &str) -> String {
    let count = output.chars().count();
    if count <= OUTPUT_CHARS {
        return output.to_owned();
    }
    output.chars().skip(count - OUTPUT_CHARS).collect()
}

/// One sentence on what to do next.
fn next_step(
    program: &ChatProgram,
    next_offset: u64,
    wait_for: Option<&str>,
    matched: Option<bool>,
) -> String {
    let id = &program.terminal_id;
    match program.state {
        ChatProgramState::Running => match (wait_for, matched) {
            (Some(text), Some(false)) => format!(
                "Still running, but {text:?} hasn't shown up yet. Wait for it with terminal_output \
                 {{terminal: \"{id}\", offset: {next_offset}, wait_for: {text:?}}}, or stop it \
                 with terminal_stop."
            ),
            _ => format!(
                "Still running in its tab. Read more with terminal_output {{terminal: \"{id}\", \
                 offset: {next_offset}}}; stop it with terminal_stop when it's no longer needed."
            ),
        },
        ChatProgramState::Exited => match program.exit_code {
            Some(0) => "It ended with exit code 0. If it should keep running, the output says why \
                        it stopped."
                .into(),
            Some(code) => format!("It ended with exit code {code}. The output above says why."),
            None => "It ended. The output above says how.".into(),
        },
        ChatProgramState::Stopped => "It was stopped.".into(),
    }
}

/// Wait until the program ends or `ms` pass, watching the session's
/// programs (which change only when one starts, ends or stops).
async fn wait_for_end(
    halterio: &Halterio,
    chat_id: &str,
    terminal: &str,
    ms: u64,
) -> anyhow::Result<()> {
    let mut watch = halterio
        .subscribe(
            methods::WATCH_CHAT_PROGRAMS,
            json!({ "chatId": chat_id, "agentOrigin": halterio.agent_origin() }),
        )
        .await
        .map_err(explain)?;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
    while let Ok(Some(item)) = tokio::time::timeout_at(deadline, watch.recv()).await {
        let snapshot: ChatProgramsSnapshot = serde_json::from_value(item)?;
        let running = snapshot
            .programs
            .iter()
            .any(|p| p.terminal_id == terminal && p.is_running());
        if !running {
            break;
        }
    }
    Ok(())
}

pub(crate) async fn call(halterio: &Halterio, name: &str, args: Value) -> anyhow::Result<Value> {
    let chat_id = halterio
        .origin()
        .chat_id
        .clone()
        .context("terminal tools work only for an agent Halterio launched in a session")?;
    let origin = halterio.agent_origin();
    let call = |method: &'static str, mut params: Value| {
        params["agentOrigin"] = origin.clone();
        async move { halterio.call(method, params).await.map_err(explain) }
    };
    let chat = chat_id.as_str();
    let read = |terminal: String, offset: Option<u64>, wait_for: Option<String>, ms: u64| async move {
        let mut params = json!({ "terminalId": terminal, "chatId": chat, "timeoutMs": ms });
        if let Some(offset) = offset {
            params["offset"] = json!(offset);
        }
        if let Some(wait_for) = wait_for {
            params["waitFor"] = json!(wait_for);
        }
        let reply = call(methods::READ_CHAT_PROGRAM_OUTPUT, params).await?;
        anyhow::Ok(serde_json::from_value::<ChatProgramOutput>(reply)?)
    };
    match name {
        RUN => {
            let params = run_params(&chat_id, &args)?;
            let wait_for = args
                .get("wait_for")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            let ms = wait_ms(&args, RUN_WAIT_SECS)?;
            let started: ChatProgram =
                serde_json::from_value(call(methods::RUN_CHAT_PROGRAM, params).await?)?;
            let terminal = started.terminal_id.clone();
            let out = match &wait_for {
                Some(text) => read(terminal.clone(), None, Some(text.clone()), ms).await?,
                None => {
                    if ms > 0 {
                        wait_for_end(halterio, &chat_id, &terminal, ms).await?;
                    }
                    read(terminal.clone(), None, None, 0).await?
                }
            };
            let program = &out.program;
            let mut result = json!({
                "terminal": program.terminal_id,
                "name": program.name,
                "command": program.command,
                "cwd": program.cwd,
                "shell": program.shell,
                "state": program.state,
                "output": cut_output(&out.output),
                "nextOffset": out.next_offset,
                "next": next_step(program, out.next_offset, wait_for.as_deref(), out.matched),
            });
            if let Some(code) = program.exit_code {
                result["exitCode"] = json!(code);
            }
            if let Some(matched) = out.matched {
                result["matched"] = json!(matched);
            }
            Ok(result)
        }
        OUTPUT => {
            let wanted = text(&args, "terminal").context("say which program in `terminal`")?;
            let terminal = resolve(&programs(halterio, &chat_id).await?, wanted)?;
            let wait_for = args
                .get("wait_for")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            let default = if wait_for.is_some() {
                OUTPUT_WAIT_SECS
            } else {
                0.0
            };
            let ms = wait_ms(&args, default)?;
            let offset = match args.get("offset") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .context("`offset` is a nextOffset (a whole number)")?,
                ),
            };
            let out = read(terminal, offset, wait_for, ms).await?;
            let mut result = json!({
                "output": if offset.is_some() { out.output.clone() } else { cut_output(&out.output) },
                "nextOffset": out.next_offset,
                "truncated": out.truncated,
                "state": out.program.state,
                "name": out.program.name,
            });
            if let Some(code) = out.program.exit_code {
                result["exitCode"] = json!(code);
            }
            if let Some(matched) = out.matched {
                result["matched"] = json!(matched);
            }
            Ok(result)
        }
        STOP => {
            let wanted = text(&args, "terminal").context("say which program in `terminal`")?;
            let terminal = resolve(&programs(halterio, &chat_id).await?, wanted)?;
            let program: ChatProgram = serde_json::from_value(
                call(
                    methods::STOP_CHAT_PROGRAM,
                    json!({ "terminalId": terminal, "chatId": chat_id }),
                )
                .await?,
            )?;
            let mut result = program_value(&program);
            result["next"] = json!(
                "Stopped, with everything it started. Its output stays readable with \
                 terminal_output until the user closes its tab."
            );
            Ok(result)
        }
        LIST => {
            let programs = programs(halterio, &chat_id).await?;
            Ok(json!({ "programs": programs.iter().map(program_value).collect::<Vec<_>>() }))
        }
        _ => bail!("unknown terminal tool {name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(id: &str, name: &str, state: ChatProgramState) -> ChatProgram {
        ChatProgram {
            terminal_id: id.into(),
            chat_id: "c1".into(),
            name: name.into(),
            command: "pnpm dev".into(),
            cwd: "/work".into(),
            shell: "zsh".into(),
            state,
            exit_code: (state == ChatProgramState::Exited).then_some(1),
            started_at: 0,
            ended_at: None,
        }
    }

    #[test]
    fn the_catalog_is_four_tools_and_says_when_to_use_them() {
        let tools = catalog();
        assert_eq!(
            tools.iter().map(|t| t.name).collect::<Vec<_>>(),
            [RUN, OUTPUT, STOP, LIST]
        );
        for tool in &tools {
            assert!(handles(tool.name));
            assert!(tool.description.len() < 2000, "{}", tool.name);
        }
        for phrase in [
            "dev server",
            "`docker compose up`",
            "keeps running after your turn ends",
            "stopped when the session is archived",
            "normal shell tool",
            "Start-Process, start or wt",
            "`name`",
            "`wait_for`",
            "One program per call",
            "commandPrompt, powerShell or wsl",
        ] {
            assert!(RUN_DESCRIPTION.contains(phrase), "{phrase}");
        }
    }

    #[test]
    fn run_arguments_become_the_hosts_params() {
        let params = run_params(
            "c1",
            &json!({
                "command": " pnpm dev ", "name": " web ", "cwd": "apps/web", "shell": "",
                "env": {"PORT": 4200, "DEBUG": true, "TOKEN": "t"}, "wait_for": "ready"
            }),
        )
        .unwrap();
        assert_eq!(
            params,
            json!({
                "chatId": "c1", "command": "pnpm dev", "name": "web", "cwd": "apps/web",
                "env": {"PORT": "4200", "DEBUG": "true", "TOKEN": "t"}
            })
        );
        assert!(run_params("c1", &json!({ "command": "  " })).is_err());
        assert!(run_params("c1", &json!({ "command": "x", "env": {"A": {}} })).is_err());
        assert!(run_params("c1", &json!({ "command": "x", "env": [1] })).is_err());
    }

    #[test]
    fn waits_are_in_seconds_and_clamped() {
        assert_eq!(wait_ms(&json!({}), RUN_WAIT_SECS).unwrap(), 5_000);
        assert_eq!(wait_ms(&json!({ "wait_secs": 1.5 }), 5.0).unwrap(), 1_500);
        assert_eq!(wait_ms(&json!({ "wait_secs": 900 }), 5.0).unwrap(), 120_000);
        assert_eq!(wait_ms(&json!({ "wait_secs": -3 }), 5.0).unwrap(), 0);
        assert_eq!(
            wait_ms(&json!({ "wait_secs": null }), 30.0).unwrap(),
            30_000
        );
        assert!(wait_ms(&json!({ "wait_secs": "soon" }), 5.0).is_err());
    }

    #[test]
    fn a_name_finds_its_program_when_it_is_unique() {
        let programs = vec![
            program("t1", "backend", ChatProgramState::Exited),
            program("t2", "backend", ChatProgramState::Running),
            program("t3", "web", ChatProgramState::Running),
            program("t4", "worker", ChatProgramState::Stopped),
            program("t5", "worker", ChatProgramState::Exited),
        ];
        assert_eq!(resolve(&programs, "t1").unwrap(), "t1");
        assert_eq!(resolve(&programs, "web").unwrap(), "t3");
        // Two called backend, one running: that one.
        assert_eq!(resolve(&programs, "backend").unwrap(), "t2");
        let error = resolve(&programs, "worker").unwrap_err().to_string();
        assert!(error.contains("t4") && error.contains("t5"), "{error}");
        let error = resolve(&programs, "db").unwrap_err().to_string();
        assert!(error.contains("t3 \"web\" (running)"), "{error}");
        assert!(
            resolve(&[], "x")
                .unwrap_err()
                .to_string()
                .contains("terminal_run")
        );
    }

    #[test]
    fn the_next_step_fits_the_state() {
        let running = program("t1", "web", ChatProgramState::Running);
        let next = next_step(&running, 42, None, None);
        assert!(
            next.contains("terminal_output {terminal: \"t1\", offset: 42}"),
            "{next}"
        );
        assert!(next.contains("terminal_stop"));
        let waiting = next_step(&running, 42, Some("ready"), Some(false));
        assert!(waiting.contains("hasn't shown up"), "{waiting}");
        let failed = program("t1", "web", ChatProgramState::Exited);
        assert_eq!(
            next_step(&failed, 0, None, None),
            "It ended with exit code 1. The output above says why."
        );
        assert_eq!(age(0, 61_000), "1m");
        assert_eq!(age(0, 3_723_000), "1h 2m");
        assert_eq!(
            cut_output(&"x".repeat(OUTPUT_CHARS + 5)).len(),
            OUTPUT_CHARS
        );
    }

    #[test]
    fn an_older_engine_is_explained() {
        let error = explain(anyhow!("RunChatProgram: unknown method: RunChatProgram"));
        assert!(
            error.to_string().contains("background service is older"),
            "{error}"
        );
        let other = explain(anyhow!("RunChatProgram: no"));
        assert_eq!(other.to_string(), "RunChatProgram: no");
    }
}

#[cfg(test)]
mod listing_tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use futures::StreamExt;
    use halterio_rpc::{RpcError, RpcReply, RpcService, memory_client, methods};
    use serde_json::{Value, json};

    use crate::halterio::{Halterio, Origin};
    use crate::tools::Tools;

    /// A host that offers programs or not (`None`: an engine from before
    /// them), runs one, and records the calls.
    struct Host {
        offers: Option<bool>,
        calls: Mutex<Vec<(String, Value)>>,
    }

    fn program(state: &str) -> Value {
        json!({
            "terminalId": "t-1", "chatId": "c1", "name": "web", "command": "pnpm dev",
            "cwd": "/work", "shell": "zsh", "state": state, "startedAt": 1
        })
    }

    #[async_trait]
    impl RpcService for Host {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            self.calls
                .lock()
                .unwrap()
                .push((method.into(), params.clone()));
            let Some(offers) = self.offers else {
                return Err(RpcError::UnknownMethod(method.into()));
            };
            match method {
                methods::CHAT_PROGRAM_TOOLS => RpcReply::value(&json!({ "available": offers })),
                methods::RUN_CHAT_PROGRAM => RpcReply::value(&program("running")),
                methods::READ_CHAT_PROGRAM_OUTPUT => RpcReply::value(&json!({
                    "output": "ready on :4200\n", "nextOffset": 30, "truncated": false,
                    "matched": params.get("waitFor").map(|_| true),
                    "program": program("running"),
                })),
                methods::STOP_CHAT_PROGRAM => RpcReply::value(&program("stopped")),
                methods::WATCH_CHAT_PROGRAMS => Ok(RpcReply::Stream(
                    futures::stream::iter([json!({ "programs": [program("running")] })])
                        .chain(futures::stream::pending())
                        .boxed(),
                )),
                _ => Err(RpcError::Failed(format!("unexpected {method}"))),
            }
        }
    }

    fn tools(offers: Option<bool>, chat: Option<&str>) -> (Tools, Arc<Host>) {
        let host = Arc::new(Host {
            offers,
            calls: Mutex::default(),
        });
        let origin = Origin {
            chat_id: chat.map(str::to_owned),
            device_id: None,
        };
        let client = memory_client(host.clone());
        (
            Tools::new(Arc::new(Halterio::with_client(client, origin))),
            host,
        )
    }

    fn names(defs: Vec<crate::tools::ToolDef>) -> Vec<&'static str> {
        defs.iter().map(|d| d.name).collect()
    }

    #[tokio::test]
    async fn the_tools_are_listed_only_when_the_host_offers_them() {
        let (on, host) = tools(Some(true), Some("c1"));
        assert_eq!(
            names(on.program_list().await),
            [
                "terminal_run",
                "terminal_output",
                "terminal_stop",
                "terminal_list"
            ]
        );
        assert_eq!(host.calls.lock().unwrap()[0].1["chatId"], "c1");
        let (off, _) = tools(Some(false), Some("c1"));
        assert!(off.program_list().await.is_empty());
        let (old_engine, _) = tools(None, Some("c1"));
        assert!(old_engine.program_list().await.is_empty());
        let (no_chat, host) = tools(Some(true), None);
        assert!(no_chat.program_list().await.is_empty());
        assert!(
            host.calls.lock().unwrap().is_empty(),
            "no chat, no question"
        );
        // Never part of the static list.
        assert!(on.list().iter().all(|t| !super::handles(t.name)));
    }

    #[tokio::test]
    async fn a_run_waits_for_its_text_and_says_what_next() {
        let (tools, host) = tools(Some(true), Some("c1"));
        let result = tools
            .call(
                "terminal_run",
                json!({ "command": "pnpm dev", "name": "web", "wait_for": "ready", "wait_secs": 20 }),
            )
            .await
            .unwrap();
        assert_eq!(result["terminal"], "t-1");
        assert_eq!(result["matched"], true);
        assert_eq!(result["output"], "ready on :4200\n");
        assert_eq!(result["nextOffset"], 30);
        assert!(result["next"].as_str().unwrap().contains("offset: 30"));
        let calls = host.calls.lock().unwrap().clone();
        assert_eq!(calls[0].0, methods::RUN_CHAT_PROGRAM);
        assert_eq!(calls[0].1["command"], "pnpm dev");
        assert_eq!(calls[0].1["agentOrigin"]["chatId"], "c1");
        let read = &calls[1].1;
        assert_eq!(calls[1].0, methods::READ_CHAT_PROGRAM_OUTPUT);
        assert_eq!(read["waitFor"], "ready");
        assert_eq!(read["timeoutMs"], 20_000);
        assert_eq!(read["chatId"], "c1");
        assert!(read.get("offset").is_none());
    }

    #[tokio::test]
    async fn output_and_stop_find_a_program_by_name() {
        let (tools, host) = tools(Some(true), Some("c1"));
        let output = tools
            .call(
                "terminal_output",
                json!({ "terminal": "web", "offset": 10 }),
            )
            .await
            .unwrap();
        assert_eq!(output["name"], "web");
        assert_eq!(output["state"], "running");
        let stopped = tools
            .call("terminal_stop", json!({ "terminal": "web" }))
            .await
            .unwrap();
        assert_eq!(stopped["state"], "stopped");
        let calls = host.calls.lock().unwrap().clone();
        let read = calls
            .iter()
            .find(|(m, _)| m == methods::READ_CHAT_PROGRAM_OUTPUT)
            .unwrap();
        assert_eq!(read.1["terminalId"], "t-1");
        assert_eq!(read.1["offset"], 10);
        assert_eq!(read.1["timeoutMs"], 0);
        let watch = calls
            .iter()
            .find(|(m, _)| m == methods::WATCH_CHAT_PROGRAMS)
            .unwrap();
        assert_eq!(
            watch.1["agentOrigin"]["chatId"], "c1",
            "the agent gate needs it"
        );
        let stop = calls
            .iter()
            .find(|(m, _)| m == methods::STOP_CHAT_PROGRAM)
            .unwrap();
        assert_eq!(stop.1["terminalId"], "t-1");
        assert_eq!(stop.1["chatId"], "c1");
        let error = tools
            .call("terminal_stop", json!({ "terminal": "db" }))
            .await
            .unwrap_err();
        assert!(error.contains("no program \"db\""), "{error}");
        let listed = tools.call("terminal_list", json!({})).await.unwrap();
        assert_eq!(listed["programs"][0]["terminal"], "t-1");
    }

    #[tokio::test]
    async fn an_older_engine_says_to_restart_it() {
        let (tools, _) = tools(None, Some("c1"));
        let error = tools
            .call("terminal_run", json!({ "command": "pnpm dev" }))
            .await
            .unwrap_err();
        assert!(error.contains("background service is older"), "{error}");
    }
}
