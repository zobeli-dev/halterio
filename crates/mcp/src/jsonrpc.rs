//! MCP stdio transport: newline-delimited JSON-RPC 2.0 on stdin/stdout.
//!
//! Requests are handled concurrently (a `wait_for_turn` may block for
//! minutes while the client keeps pinging); responses are serialized through
//! one writer task so frames never interleave. Notifications from the client
//! (`notifications/initialized`, `notifications/cancelled`) are accepted and
//! ignored — there is no server-side state to initialize or cancel.

use std::sync::Arc;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::tools::Tools;

/// Protocol revisions this server knows. The client's requested revision
/// is echoed when it is one of these; otherwise the newest is offered and
/// the client decides whether to continue (per the MCP handshake rules).
const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const LATEST_PROTOCOL: &str = "2025-06-18";

/// What every agent reads, after `tools::LEAD` (which introduces Halterio).
/// Claude Code keeps only the first 4,096 characters of a stdio server's
/// instructions, the lead and side chats' preface included
/// (`Tools::instructions`): keep delegation ahead of the rest
/// (`delegation_guidance_fits_claude_codes_instruction_cut`).
pub(crate) const INSTRUCTIONS: &str = "\
Each chat runs on a device, optionally in a project (a folder on that device). \
Chats are referenced by full id, a unique id prefix, or an exact title. `whoami` says \
which chat you speak from; your messages are attributed to it, and a chat can't message \
itself. `send_message` with `wait: true` returns a chat's reply. In `create_chat` (or a \
`create_chats` request), `kind: side` makes a side chat, a child of `parent` or of your chat \
(the default when you speak from one); `kind: chat` makes a standalone session for the person, \
with no parent. Find hosts with `list_devices`, `list_projects {device}`, `list_harnesses \
{device}` and `list_models {device, harness}`; a project fixes its host. Use listed ids when \
names repeat.\n\
\n\
Delegating: start independent tasks together, with one `create_chats` call and a prompt per \
request (it runs them at once even if you call tools one at a time), or `send_messages` to \
existing chats. A child doesn't see your conversation, so its prompt must say everything. When \
two or more children may write files in the same git project at once, give each `worktree: \
true`, its own `halterio/<name>` branch (to build on your work, commit it and pass `worktree: \
{base: \"<your branch>\"}`). Then wait or end your turn. `wait_for_chats` returns each child \
as it settles; pass its `pending` ids to the next call. With nothing to do until they finish, \
end your turn instead: a side chat reports back when its turn ends, stops on a question or \
fails, and that starts a new turn for you, so don't poll. Side chats end with \
`report_result`; waits and reports carry its `result` (status, summary, branch, files) in place \
of the last reply. A child that is `awaitingInput` has asked a question: answer it with \
`respond_to_input` if you know the answer; the person is notified too. To take back a worktree \
child's work, read its `checkout` with `get_chat`, merge its branch with git in your checkout \
(no tool merges), then `archive_chat` with `remove_worktree: true`; removing the worktree with \
git leaves the chat behind.\n\
\n\
Any provider `list_harnesses` marks `connected` can take work, whichever you run on: pass \
`harness` and a model from `list_models`. Side chats go `orchestration.maxDepth` levels deep \
(default 1: a chat with a parent can't create chats; up to 3, where a side chat's own side \
chats report to it). A chat tree runs at most `orchestration.maxLiveChildren` side chats at \
once (default 8); past that, creation is refused with the running ones' ids: wait for one or \
`interrupt_chat` one, then create again (archiving doesn't stop a turn). `cloud: true` runs a \
child on the user's Cloud computer (never a new machine) with its signed-in agents.\n\
\n\
Mesh: the user's other signed-in devices can run your delegates too. `mesh` shows each device, \
whether it is online, its connected harnesses and its projects. Pass a device id (and a project \
on it) to `create_chat` to run the child there; waits, `read_chat` and `send_message` reach it \
across machines. It sees only that device's files, so have it push a branch or reply with its \
results. Use another machine when one is busy or another has the project, harness or hardware \
the task needs. Skip a device `mesh` marks `takesAgentWork: false`, and when Mesh is off, work \
on this device only.\n\
\n\
When a chart, table, diagram, dashboard, or 3D view would say more than prose and \
`show_visual` is available, write a Luau visual script and show it with `show_visual` before \
your final reply. Halterio renders it natively in its own style (no cards or boxed panels; \
theme colors), above that reply, so don't announce or restate it. To change Halterio's own \
window instead (a clock on the new-session canvas, a chip by the message box, a sidebar badge, \
a panel), make a customization: `create_customization`, not a visual, page or design.\n\
\n\
Prefer `show_visual` for charts, tables, dashboards and anything live, and Mermaid in Markdown \
for a simple diagram. An HTML page (one you already have, a JavaScript library, free CSS layout) \
is a design: put it under `designs/` and show it with `design_open`.\n\
\n\
When `screenshot` and `computer_action` are available and the user turned on Computer Use, you \
can see and operate this computer's screen: look, do one action, look at the result, repeat.\n\
\n\
Designs (mockups, prototypes, screens) are self-contained HTML files under `designs/` in the \
checkout, e.g. `designs/onboarding.html`; assets go under `designs/` too (e.g. \
`designs/assets/logo.svg`, by relative path), and https fonts, images or CDN scripts are fine. \
The Design view loads nothing outside `designs/` (nor files whose name starts with a dot), and \
a design's fetch/XHR can only reach `designs/`. Before the first design in a project, read `designs/design-system.md`, or create it from \
the codebase (tokens, type, colour, components), and follow it. Declare spacing, radius and \
colour as CSS custom properties in a `:root` rule with a trailing `/* @tweak <min> <max> [step] */` \
or `/* @tweak color */` comment, so the user gets sliders. After writing a design, show it with \
`design_open`, check it with `design_screenshot` and `design_console`, and fix problems before \
replying. A design comment in the user's message names an element by CSS selector (`body \
(whole page, mobile 390 px)` means the whole design at that viewport): edit that element. Each \
project's canvas is `designs/canvas.json`, all its designs side by side; new designs appear on it \
automatically. To put variants side by side, add frames: `{\"frames\": [{\"id\", \"path\", \
\"viewport\": \"desktop|tablet|mobile|<px>\", \"x\", \"y\"}]}` (a desktop frame is 1440×900 board \
px); `design_open {canvas: true}` shows it.\n\
\n\
When the `simulator_*` tools are available and the user allowed agent access, you can open this \
machine's iOS Simulators and Android Emulators in the chat's side pane and look at them; prefer \
them over raw `xcrun simctl boot` and `adb` for starting and seeing a device.\n\
\n\
A login, token, password, PIN or pairing code only the user can give: call `request_secret`, \
never ask for it in chat.";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// Serve MCP on this process's stdin/stdout until stdin closes.
pub async fn serve_stdio(tools: Arc<Tools>) -> anyhow::Result<()> {
    let (out_tx, mut out_rx) = mpsc::channel::<String>(64);
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(line) = out_rx.recv().await {
            if stdout.write_all(line.as_bytes()).await.is_err()
                || stdout.write_all(b"\n").await.is_err()
                || stdout.flush().await.is_err()
            {
                break;
            }
        }
    });

    // A connector that comes up after the harness listed the tools (IM9).
    let announcer = tools
        .tool_list_changes()
        .map(|changes| tokio::spawn(announce_list_changes(changes, out_tx.clone())));

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(err) => {
                let _ = out_tx
                    .send(
                        error_response(Value::Null, PARSE_ERROR, &format!("parse error: {err}"))
                            .to_string(),
                    )
                    .await;
                continue;
            }
        };
        let Some(response) = route(&tools, message, &out_tx) else {
            continue;
        };
        let _ = out_tx.send(response.to_string()).await;
    }
    // The announcer holds a sender too; the writer ends when all are gone.
    if let Some(announcer) = announcer {
        announcer.abort();
        let _ = announcer.await;
    }
    drop(out_tx);
    let _ = writer.await;
    Ok(())
}

/// Send `notifications/tools/list_changed` each time the upstream tools
/// change, until the transport closes.
async fn announce_list_changes(
    mut changes: tokio::sync::watch::Receiver<u64>,
    out: mpsc::Sender<String>,
) {
    while changes.changed().await.is_ok() {
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" });
        if out.send(note.to_string()).await.is_err() {
            break;
        }
    }
}

/// Classify one inbound message. Requests are answered asynchronously via
/// `out`; an immediate `Some` is a synchronous error reply.
pub(crate) fn route(
    tools: &Arc<Tools>,
    message: Value,
    out: &mpsc::Sender<String>,
) -> Option<Value> {
    let Some(object) = message.as_object() else {
        return Some(error_response(
            Value::Null,
            INVALID_REQUEST,
            "expected a JSON-RPC object",
        ));
    };
    let id = object.get("id").cloned();
    let method = object
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    match (id, method) {
        (Some(id), Some(method)) => {
            let tools = tools.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let response = handle_request(&tools, id, &method, params).await;
                let _ = out.send(response.to_string()).await;
            });
            None
        }
        (None, Some(method)) => {
            tracing::debug!(method, "mcp: notification");
            None
        }
        // A response to a server-initiated request: we never send any.
        (Some(_), None) => None,
        (None, None) => Some(error_response(
            Value::Null,
            INVALID_REQUEST,
            "missing method",
        )),
    }
}

/// Answer one request. Public for tests and for embedding the dispatcher
/// behind another transport.
pub async fn handle_request(tools: &Tools, id: Value, method: &str, params: Value) -> Value {
    match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(LATEST_PROTOCOL);
            let version = if PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                LATEST_PROTOCOL
            };
            // Asked of the host once, here: a session started while its
            // switch was off gets neither the tools nor the note.
            let sandbox = !tools.sandbox_list().await.is_empty();
            ok_response(
                id,
                json!({
                    "protocolVersion": version,
                    // Upstream tools (connectors) may come up after the first list.
                    "capabilities": { "tools": { "listChanged": tools.tool_list_changes().is_some() } },
                    "serverInfo": {
                        "name": "halterio",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "instructions": tools.instructions_with_sandbox(INSTRUCTIONS, sandbox),
                }),
            )
        }
        "ping" => ok_response(id, json!({})),
        "tools/list" => {
            let mut defs = tools.list();
            defs.extend(tools.sandbox_list().await);
            defs.extend(tools.program_list().await);
            let mut list = serde_json::to_value(defs).unwrap_or_else(|_| json!([]));
            if let Some(list) = list.as_array_mut() {
                list.extend(tools.proxied_list().await);
            }
            ok_response(id, json!({ "tools": list }))
        }
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return error_response(id, INVALID_PARAMS, "tools/call needs a tool name");
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            // The sandbox and terminal tools are listed by the host's word;
            // the host checks again when one is called.
            if !tools.has(name)
                && !crate::cloud_sandbox::handles(name)
                && !crate::terminal_programs::handles(name)
            {
                if let Some(result) = tools.proxied_call(name, arguments).await {
                    return ok_response(id, result);
                }
                return error_response(id, INVALID_PARAMS, &format!("unknown tool: {name}"));
            }
            match tools.call(name, arguments).await {
                Ok(mut value) => {
                    // A screenshot travels as an image block, not as base64 text,
                    // and an app's tree as plain text, not escaped JSON.
                    let image = crate::computer::take_image(&mut value);
                    let as_is = crate::computer::take_text(&mut value);
                    // Clients that find `structuredContent` may show the model
                    // only that (Codex does), so a result whose image or text
                    // lives in `content` alone must not carry it: what's left
                    // after taking them out is the least of the result.
                    let structured = (image.is_none() && as_is.is_none())
                        .then(|| wrap_structured(value.clone()));
                    let text = as_is.unwrap_or_else(|| pretty(&value));
                    let mut content = vec![json!({ "type": "text", "text": text })];
                    content.extend(image);
                    let mut result = json!({ "content": content, "isError": false });
                    if let Some(structured) = structured {
                        result["structuredContent"] = structured;
                    }
                    ok_response(id, result)
                }
                Err(message) => ok_response(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": message }],
                        "isError": true,
                    }),
                ),
            }
        }
        // Optional capabilities we do not advertise; answer empty rather
        // than erroring so permissive clients do not log noise.
        "resources/list" => ok_response(id, json!({ "resources": [] })),
        "prompts/list" => ok_response(id, json!({ "prompts": [] })),
        other => error_response(id, METHOD_NOT_FOUND, &format!("unknown method: {other}")),
    }
}

/// `structuredContent` must be an object; arrays and scalars are wrapped.
fn wrap_structured(value: Value) -> Value {
    if value.is_object() {
        value
    } else {
        json!({ "result": value })
    }
}

fn pretty(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn ok_response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}
