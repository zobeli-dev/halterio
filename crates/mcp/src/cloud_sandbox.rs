//! Cloud sandboxes (docs/design/cloud-sandboxes.md): tools that run
//! commands on a Cloud machine of the session's own, while the agent keeps
//! working here. Listed only when the session's host says the session may
//! use them (`CloudSandboxTools`: the switches and a connected cloud
//! provider); the host
//! checks again on every call.
//!
//! Claude Code cuts a server's instructions at 4,096 characters, so the
//! guidance lives in the descriptions.

use anyhow::Context;
use halterio_rpc::methods;
use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const RUN: &str = "sandbox_run";
pub(crate) const STATUS: &str = "sandbox_status";
pub(crate) const OUTPUT: &str = "sandbox_output";
pub(crate) const STOP_RUN: &str = "sandbox_stop_run";
pub(crate) const EXPOSE: &str = "sandbox_expose";
pub(crate) const RELEASE: &str = "sandbox_release";

/// What the server's instructions say, first, when the tools are offered to
/// a top-level session (`Tools::instructions_with_sandbox`). As short as it
/// can be: Claude Code keeps 4,096 characters of the instructions, and each
/// one here pushes one off the end of the visuals paragraph.
pub(crate) const INSTRUCTIONS: &str = "\
Sandbox: asked to run something in a sandbox or in the cloud, call `sandbox_run` (this \
session's own Cloud sandbox), not another sandbox skill or CLI unless the user names it.\n\n";

const RUN_DESCRIPTION: &str = "\
Run a shell command in this session's sandbox: a Cloud machine of its own, so builds, test \
suites, dev servers and anything heavy don't slow down or disturb other agents on this computer \
(no fights over cores, memory or ports). Use it for those, and for anything that binds a port. \
Don't use it for git, quick reads or edits: make edits here with your usual tools; commits, \
pushes and pull requests happen here too.\n\
How it works: before each run your session's files (tracked changes and new files that aren't \
ignored) are synced to the sandbox, so run right after editing. Ignored files (node_modules, \
target/, build caches) don't travel: they stay on the sandbox between runs, so the first install \
or build is slow and later ones fast. After a blocking run, files it changed come back to your \
folder (uncommitted); `changedFiles` lists them and `patch` says whether they were applied. The \
first call makes the sandbox and syncs everything, which can take a minute; `steps` says what \
happened.\n\
The sandbox has no credentials: no GitHub token, no AI keys. Private dependencies that need a \
token won't install unless you pass one in `env` (which applies to this command only and is \
never stored). It runs in the user's own cloud provider account, which bills them while it is \
awake, for each machine; it stops by itself when idle, unless the user turned that off, and \
wakes on the next run.\n\
- `background: true` for servers and watchers: returns at once with a run id; read output with \
sandbox_output, stop with sandbox_stop_run, get a URL with sandbox_expose. While a background \
run is alive, other runs don't sync your edits (stop it and start it again to pick them up).\n\
- `needs` asks for a bigger machine ({cores, memory_gb}) or a GPU (`gpu: true`); the sandbox is \
resized when needed.\n\
- `timeout_secs`: default 600, at most 3600 for a blocking run.\n\
- `sandbox` (a short name, like \"tests-2\" or \"arm\") runs it on another sandbox of this \
session: another machine with its own copy of your files and its own ignored files and caches, \
made on its first run. Use it to split slow work across machines (test shards, builds for \
several targets): one name per part, run them as parallel tool calls or with `background: \
true`. Halterio sets no limit, but every awake machine is on the user's own bill: use as many as \
the work really needs, not more, and release each (sandbox_release) as soon as you are done with \
it. The user may have set a maximum for all their agents (sandbox_status says). A `warning` in a \
result means many machines run now: say so to the user if the work needs them, else release some. \
Leave `sandbox` out for the session's first one.\n\
Runs in one sandbox take turns: a second blocking run waits for the first. Runs in different \
sandboxes go at once; their changes come back to your folder unless a file they touch changed \
here meanwhile (then they're held).";

const STATUS_DESCRIPTION: &str = "\
This session's sandbox: its state and size, live and recent runs with the end of their output, \
public URLs from sandbox_expose, hours awake (`hoursUsed`), and changes from a run that weren't applied \
(because files it changed were changed here while it ran). Null sandbox: none yet; sandbox_run \
makes one. Also `others` (the session's named sandboxes: state, size, live runs, last run) and \
how many machines run in the user's cloud account (`running`: every one is billed to them), the \
most the user lets agents run at once (`maximum`; null: no maximum) and a `warning` when many \
run. `sandbox`: one named sandbox in full.";

const OUTPUT_DESCRIPTION: &str = "\
Read a sandbox run's output from a byte offset (64 KB at a time): a background run's, or more of \
a long blocking run's than sandbox_run returned. Pass `nextOffset` back as `offset` to read on; \
`done` is true once the run ended and everything is read.";

const STOP_DESCRIPTION: &str =
    "Stop a run in any of this session's sandboxes (its whole process group).";

const EXPOSE_DESCRIPTION: &str = "\
Get a URL for a port on this session's sandbox (or the named `sandbox`), to open a dev server or \
preview there. The URL \
is public: anyone with it can reach that port while the sandbox is awake, so don't expose \
anything that holds secrets. Start the server first with sandbox_run (background: true), \
listening on 0.0.0.0.";

const RELEASE_DESCRIPTION: &str = "\
Stop this session's sandbox (or the named `sandbox`, or `all: true` for every one) now instead of \
waiting for it to idle out: the user's cloud provider bills them while it is awake. Do it for \
every machine you are done with. The next sandbox_run wakes it, with \
its ignored files (caches) still there. `delete: true` removes it and everything on it; the next \
run starts from scratch. Background runs stop either way.";

/// The `sandbox` argument every tool that acts on one sandbox takes.
static SANDBOX_PROPERTY: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    json!({
        "type": "string",
        "pattern": "^[a-z0-9][a-z0-9-]{0,23}$",
        "description": "Which of the session's sandboxes, by name (made on its first sandbox_run). Leave it out for its first."
    })
});

pub(crate) fn catalog() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: RUN,
            description: RUN_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "A bash command, run in the session's folder (or `cwd`)."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "A folder relative to the session's folder."
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "description": "Stop it after this many seconds (default 600, at most 3600; background: 12 hours)."
                    },
                    "background": {
                        "type": "boolean",
                        "description": "Return at once and leave it running (servers, watchers)."
                    },
                    "needs": {
                        "type": "object",
                        "description": "What the command needs; the sandbox is resized to fit.",
                        "properties": {
                            "cores": { "type": "integer" },
                            "memory_gb": { "type": "number" },
                            "gpu": { "type": "boolean" }
                        }
                    },
                    "env": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "Environment for this command only; never stored or logged."
                    },
                    "sandbox": SANDBOX_PROPERTY.clone()
                },
                "required": ["command"]
            }),
        },
        ToolDef {
            name: STATUS,
            description: STATUS_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": { "sandbox": SANDBOX_PROPERTY.clone() }
            }),
        },
        ToolDef {
            name: OUTPUT,
            description: OUTPUT_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "run": { "type": "string", "description": "The run id (r-…), from any of the session's sandboxes." },
                    "offset": { "type": "integer", "description": "Byte offset to read from (default 0)." }
                },
                "required": ["run"]
            }),
        },
        ToolDef {
            name: STOP_RUN,
            description: STOP_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": { "run": { "type": "string", "description": "The run id (r-…), from any of the session's sandboxes." } },
                "required": ["run"]
            }),
        },
        ToolDef {
            name: EXPOSE,
            description: EXPOSE_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "port": { "type": "integer", "description": "The TCP port the server listens on." },
                    "sandbox": SANDBOX_PROPERTY.clone()
                },
                "required": ["port"]
            }),
        },
        ToolDef {
            name: RELEASE,
            description: RELEASE_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "delete": { "type": "boolean", "description": "Delete it instead of stopping it." },
                    "sandbox": SANDBOX_PROPERTY.clone(),
                    "all": { "type": "boolean", "description": "Every sandbox of this session." }
                }
            }),
        },
    ]
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(name, RUN | STATUS | OUTPUT | STOP_RUN | EXPOSE | RELEASE)
}

/// Whether the session's host offers sandboxes to this agent. An engine
/// from before sandboxes, or no chat, offers none.
pub(crate) async fn offered(halterio: &Halterio) -> bool {
    let Some(chat_id) = halterio.origin().chat_id.clone() else {
        return false;
    };
    halterio
        .call(
            methods::CLOUD_SANDBOX_TOOLS,
            json!({ "chatId": chat_id, "agentOrigin": halterio.agent_origin() }),
        )
        .await
        .ok()
        .and_then(|reply| reply.get("available").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// `CloudSandboxRun`'s params for `sandbox_run`'s arguments.
pub(crate) fn run_params(chat_id: &str, args: &Value) -> anyhow::Result<Value> {
    let command = args
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .context("say what to run in `command`")?;
    let needs = match args.get("needs") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Object(needs)) => json!({
            "cores": needs.get("cores").and_then(Value::as_u64),
            "memoryGb": needs.get("memory_gb").or_else(|| needs.get("memoryGb")).and_then(Value::as_f64),
            "gpu": needs.get("gpu").and_then(Value::as_bool).unwrap_or(false),
        }),
        Some(_) => anyhow::bail!("`needs` is an object: {{cores?, memory_gb?, gpu?}}"),
    };
    let env = match args.get("env") {
        None | Some(Value::Null) => json!({}),
        Some(Value::Object(env)) => {
            let mut out = serde_json::Map::new();
            for (key, value) in env {
                let value = match value {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => anyhow::bail!("`env.{key}` must be a string"),
                };
                out.insert(key.clone(), Value::String(value));
            }
            Value::Object(out)
        }
        Some(_) => anyhow::bail!("`env` is an object of strings"),
    };
    let sandbox = sandbox_arg(args)?;
    Ok(json!({
        "chatId": chat_id,
        "sandbox": sandbox,
        "command": command,
        "cwd": args.get("cwd").and_then(Value::as_str),
        "timeoutSecs": args.get("timeout_secs").or_else(|| args.get("timeoutSecs")).and_then(Value::as_u64),
        "background": args.get("background").and_then(Value::as_bool).unwrap_or(false),
        "needs": needs,
        "env": env,
    }))
}

/// The `sandbox` argument: a name the edge takes, or none (the session's
/// first). The host checks it again.
fn sandbox_arg(args: &Value) -> anyhow::Result<Option<String>> {
    match args.get("sandbox") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(name)) if name.trim().is_empty() => Ok(None),
        Some(Value::String(name))
            if halterio_proto::cloud_sandbox::valid_sandbox_name(name.trim()) =>
        {
            Ok(Some(name.trim().to_string()))
        }
        Some(other) => anyhow::bail!(
            "`sandbox` is a short name: 1 to 24 lowercase letters, digits and dashes, starting \
             with a letter or digit (like \"tests\" or \"build-arm\"), not {other}"
        ),
    }
}

fn run_id(args: &Value) -> anyhow::Result<String> {
    args.get("run")
        .or_else(|| args.get("runId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_owned)
        .context("say which run in `run` (its id, r-…)")
}

/// The status for the agent: live runs and the five newest, each with the
/// last 2 KB of output.
fn trim_status(mut status: Value) -> Value {
    const AGENT_TAIL: usize = 2048;
    if let Some(runs) = status.get_mut("runs").and_then(Value::as_array_mut) {
        let mut kept = Vec::new();
        for (index, run) in runs.drain(..).enumerate() {
            let live = run.get("endedAt").is_none_or(Value::is_null);
            if index >= 5 && !live {
                continue;
            }
            let mut run = run;
            if let Some(tail) = run.get("tail").and_then(Value::as_str) {
                let cut = tail.len().saturating_sub(AGENT_TAIL);
                let cut = (cut..=tail.len())
                    .find(|i| tail.is_char_boundary(*i))
                    .unwrap_or(tail.len());
                run["tail"] = json!(&tail[cut..]);
            }
            kept.push(run);
        }
        *runs = kept;
    }
    status
}

pub(crate) async fn call(halterio: &Halterio, name: &str, args: Value) -> anyhow::Result<Value> {
    let chat_id = halterio
        .origin()
        .chat_id
        .clone()
        .context("sandboxes work only for an agent Halterio launched in a session")?;
    // The host holds the call to the session it names here (`agentOrigin`),
    // never another one.
    let origin = halterio.agent_origin();
    let call = |method: &'static str, mut params: Value| {
        params["agentOrigin"] = origin.clone();
        halterio.call(method, params)
    };
    match name {
        RUN => {
            let params = run_params(&chat_id, &args)?;
            call(methods::CLOUD_SANDBOX_RUN, params).await
        }
        STATUS => {
            let sandbox = sandbox_arg(&args)?;
            let status = call(
                methods::CLOUD_SANDBOX_RUNS,
                json!({ "chatId": chat_id, "sandbox": sandbox }),
            )
            .await?;
            Ok(trim_status(status))
        }
        OUTPUT => {
            let run = run_id(&args)?;
            call(
                methods::CLOUD_SANDBOX_OUTPUT,
                json!({
                    "chatId": chat_id,
                    "runId": run,
                    "offset": args.get("offset").and_then(Value::as_u64).unwrap_or(0),
                    "limit": 64 * 1024,
                }),
            )
            .await
        }
        STOP_RUN => {
            let run = run_id(&args)?;
            call(
                methods::CLOUD_SANDBOX_STOP_RUN,
                json!({ "chatId": chat_id, "runId": run }),
            )
            .await
        }
        EXPOSE => {
            let port = args
                .get("port")
                .and_then(Value::as_u64)
                .filter(|p| (1..=65535).contains(p))
                .context("`port` is a TCP port number (1–65535)")?;
            let sandbox = sandbox_arg(&args)?;
            let mut reply = call(
                methods::CLOUD_SANDBOX_EXPOSE,
                json!({ "chatId": chat_id, "port": port, "sandbox": sandbox }),
            )
            .await?;
            reply["public"] = json!(true);
            reply["next"] = json!(
                "Anyone with this URL reaches the port while the sandbox is awake. Give it to the \
                 user if they should look."
            );
            Ok(reply)
        }
        RELEASE => {
            let delete = args.get("delete").and_then(Value::as_bool).unwrap_or(false);
            let all = args.get("all").and_then(Value::as_bool).unwrap_or(false);
            let sandbox = sandbox_arg(&args)?;
            call(
                methods::CLOUD_SANDBOX_RELEASE,
                json!({ "chatId": chat_id, "delete": delete, "sandbox": sandbox, "all": all }),
            )
            .await
        }
        _ => anyhow::bail!("unknown sandbox tool {name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_is_small_and_every_description_fits() {
        let tools = catalog();
        assert_eq!(tools.len(), 6);
        for tool in &tools {
            assert!(handles(tool.name));
            assert!(tool.name.starts_with("sandbox_"));
        }
        assert!(RUN_DESCRIPTION.contains("no credentials"));
        assert!(RUN_DESCRIPTION.contains("`sandbox`") && RUN_DESCRIPTION.contains("release"));
        // No limit of ours: the bill is the user's, and so is the maximum.
        assert!(RUN_DESCRIPTION.contains("as many as the work really needs"));
        assert!(RUN_DESCRIPTION.contains("`warning`") && STATUS_DESCRIPTION.contains("`maximum`"));
        for tool in &tools {
            assert!(!tool.description.contains("sessionLimit"), "{}", tool.name);
            assert!(!tool.description.contains("up to 8"), "{}", tool.name);
        }
        for tool in [RUN, STATUS, EXPOSE, RELEASE] {
            let def = tools.iter().find(|t| t.name == tool).unwrap();
            assert!(
                def.input_schema["properties"]["sandbox"].is_object(),
                "{tool} takes `sandbox`"
            );
        }
        for description in [RUN_DESCRIPTION, RELEASE_DESCRIPTION] {
            assert!(description.contains("bills them while it is"));
        }
        assert!(EXPOSE_DESCRIPTION.contains("public"));
    }

    #[test]
    fn run_arguments_become_the_hosts_params() {
        let params = run_params(
            "c1",
            &json!({
                "command": " cargo test ", "cwd": "crates/x", "timeout_secs": 900,
                "needs": {"cores": 8, "memory_gb": 16, "gpu": false},
                "env": {"NPM_TOKEN": "t", "N": 3}
            }),
        )
        .unwrap();
        assert_eq!(
            params,
            json!({
                "chatId": "c1", "sandbox": null, "command": "cargo test", "cwd": "crates/x",
                "timeoutSecs": 900, "background": false,
                "needs": {"cores": 8, "memoryGb": 16.0, "gpu": false},
                "env": {"NPM_TOKEN": "t", "N": "3"}
            })
        );
        assert!(run_params("c1", &json!({ "command": "  " })).is_err());
        assert_eq!(
            run_params("c1", &json!({ "command": "x", "sandbox": "tests-2" })).unwrap()["sandbox"],
            "tests-2"
        );
        assert!(run_params("c1", &json!({ "command": "x", "sandbox": "Tests" })).is_err());
        assert!(run_params("c1", &json!({ "command": "x", "sandbox": 3 })).is_err());
        assert!(run_params("c1", &json!({ "command": "x", "env": {"A": {}} })).is_err());
    }

    #[test]
    fn the_agents_status_keeps_live_runs_and_short_tails() {
        let runs: Vec<Value> = (0..8)
            .map(|i| {
                json!({
                    "id": format!("r-{i}"),
                    "tail": "x".repeat(5000),
                    "endedAt": if i == 7 { Value::Null } else { json!(1) },
                })
            })
            .collect();
        let status = trim_status(json!({ "runs": runs }));
        let runs = status["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 6);
        assert_eq!(runs[5]["id"], "r-7");
        assert_eq!(runs[0]["tail"].as_str().unwrap().len(), 2048);
    }
}

#[cfg(test)]
mod listing_tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use halterio_rpc::{RpcError, RpcReply, RpcService, memory_client, methods};
    use serde_json::{Value, json};

    use crate::halterio::{Halterio, Origin};
    use crate::tools::Tools;

    /// A host engine that offers sandboxes or not, and records the calls.
    struct Host {
        offers: Option<bool>,
        calls: Mutex<Vec<(String, Value)>>,
    }

    #[async_trait]
    impl RpcService for Host {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            self.calls
                .lock()
                .unwrap()
                .push((method.into(), params.clone()));
            match method {
                methods::CLOUD_SANDBOX_TOOLS => match self.offers {
                    Some(available) => RpcReply::value(&json!({ "available": available })),
                    None => Err(RpcError::Failed(format!("unknown method {method}"))),
                },
                methods::CLOUD_SANDBOX_RUN => RpcReply::value(&json!({
                    "runId": "r-1", "command": params["command"], "exitCode": 0,
                    "output": "ok\n", "outputBytes": 3, "outputComplete": true,
                    "sandbox": {"id": "sb-1", "state": "idle", "machine": "default", "cores": 4, "memoryGb": 8},
                    "changedFiles": [], "patch": "none", "steps": [], "next": "", "durationMs": 5,
                })),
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

    #[tokio::test]
    async fn the_tools_are_listed_only_when_the_host_offers_them() {
        let names =
            |defs: Vec<crate::tools::ToolDef>| defs.iter().map(|d| d.name).collect::<Vec<_>>();
        let (on, _) = tools(Some(true), Some("c1"));
        assert_eq!(
            names(on.sandbox_list().await),
            [
                "sandbox_run",
                "sandbox_status",
                "sandbox_output",
                "sandbox_stop_run",
                "sandbox_expose",
                "sandbox_release"
            ]
        );
        let (off, _) = tools(Some(false), Some("c1"));
        assert!(off.sandbox_list().await.is_empty());
        let (old_engine, _) = tools(None, Some("c1"));
        assert!(old_engine.sandbox_list().await.is_empty());
        let (no_chat, host) = tools(Some(true), None);
        assert!(no_chat.sandbox_list().await.is_empty());
        assert!(
            host.calls.lock().unwrap().is_empty(),
            "no chat, no question"
        );
        // Never part of the static list.
        assert!(on.list().iter().all(|t| !super::handles(t.name)));
    }

    /// A host whose `CloudSandboxRun` answers only once two are in flight:
    /// served one after the other, neither would ever answer.
    struct TwoAtOnce {
        barrier: tokio::sync::Barrier,
    }

    #[async_trait]
    impl RpcService for TwoAtOnce {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::CLOUD_SANDBOX_TOOLS => RpcReply::value(&json!({ "available": true })),
                methods::CLOUD_SANDBOX_RUN => {
                    tokio::time::timeout(std::time::Duration::from_secs(5), self.barrier.wait())
                        .await
                        .map_err(|_| RpcError::Failed("ran one after the other".into()))?;
                    RpcReply::value(&json!({ "runId": "r-1", "sandbox": params["sandbox"] }))
                }
                _ => Err(RpcError::Failed(format!("unexpected {method}"))),
            }
        }
    }

    #[tokio::test]
    async fn two_runs_of_one_session_are_served_at_once() {
        let origin = Origin {
            chat_id: Some("c1".into()),
            device_id: None,
        };
        let host = Arc::new(TwoAtOnce {
            barrier: tokio::sync::Barrier::new(2),
        });
        let tools = Arc::new(Tools::new(Arc::new(Halterio::with_client(
            memory_client(host),
            origin,
        ))));
        let (out, mut answers) = tokio::sync::mpsc::channel(8);
        for (id, sandbox) in [(1, Value::Null), (2, json!("b"))] {
            let request = json!({
                "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": { "name": "sandbox_run", "arguments": { "command": "make", "sandbox": sandbox } }
            });
            assert!(crate::jsonrpc::route(&tools, request, &out).is_none());
        }
        for _ in 0..2 {
            let answer = tokio::time::timeout(std::time::Duration::from_secs(10), answers.recv())
                .await
                .expect("both answer")
                .unwrap();
            assert!(
                !answer.contains("one after the other") && !answer.contains("isError\":true"),
                "{answer}"
            );
        }
    }

    #[tokio::test]
    async fn a_run_goes_to_the_host_for_this_session_and_its_result_comes_back_whole() {
        let (tools, host) = tools(Some(true), Some("c1"));
        let result = tools
            .call(
                "sandbox_run",
                json!({ "command": "make", "background": false }),
            )
            .await
            .unwrap();
        assert_eq!(result["exitCode"], 0);
        assert_eq!(result["sandbox"]["cores"], 4);
        let calls = host.calls.lock().unwrap().clone();
        assert_eq!(calls[0].0, methods::CLOUD_SANDBOX_RUN);
        assert_eq!(calls[0].1["chatId"], "c1");
        assert_eq!(calls[0].1["command"], "make");
    }
}
