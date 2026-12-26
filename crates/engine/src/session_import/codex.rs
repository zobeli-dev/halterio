//! Codex's session store: one "rollout" JSONL file per thread at
//! `<home>/sessions/YYYY/MM/DD/rollout-<time>-<thread-id>.jsonl`, moved to
//! `<home>/archived_sessions/` when archived (verified against codex-cli
//! 0.167.0, which still writes rollouts beside its newer SQLite indexes).
//!
//! Each line is `{timestamp, type, payload}`. The first is `session_meta`
//! (thread id, cwd, git, where it came from); the conversation is the
//! `response_item` lines (the model's own input and output items:
//! `message`, `reasoning`, `function_call` and its `function_call_output`,
//! `custom_tool_call`, `local_shell_call`, `web_search_call`). `event_msg`,
//! `turn_context` and token records are bookkeeping. Codex injects its
//! context (`<environment_context>`, AGENTS.md, skills) as user and
//! developer messages; those aren't the person's requests.

use std::path::{Path, PathBuf};

use serde_json::Value;

use halterio_proto::session_import::CliSession;
use halterio_proto::{HarnessId, ToolCall};

use super::{Loaded, TranscriptBuilder, head_lines, modified_ms, rfc3339_ms, title_of};

/// The newest threads under `home`, headers only. `Ok(None)` when neither
/// directory exists.
pub fn list(home: &Path) -> Result<Option<Vec<CliSession>>, String> {
    let mut files = Vec::new();
    let mut any = false;
    for dir in ["sessions", "archived_sessions"] {
        let root = home.join(dir);
        if root.is_dir() {
            any = true;
            rollouts(&root, 0, &mut files);
        }
    }
    if !any {
        return Ok(None);
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(Some(
        files
            .into_iter()
            .filter_map(|(updated_at, path)| header(&path, updated_at))
            .take(super::LIST_LIMIT)
            .collect(),
    ))
}

/// Rollout files below `dir` (the date folders go three deep).
fn rollouts(dir: &Path, depth: usize, out: &mut Vec<(i64, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && depth < 3 {
            rollouts(&path, depth + 1, out);
        } else if is_rollout(&path) {
            out.push((modified_ms(&path), path));
        }
    }
}

fn is_rollout(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "jsonl")
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("rollout-"))
}

/// A line's payload: wrapped (`{type, payload}`, current) or bare (rollouts
/// written before the wrapper, whose lines are the items themselves).
fn payload(line: &Value) -> (&str, &Value) {
    match (
        line.get("type").and_then(Value::as_str),
        line.get("payload"),
    ) {
        (Some(kind), Some(payload)) => (kind, payload),
        _ => ("response_item", line),
    }
}

struct Meta {
    id: String,
    cwd: String,
    branch: Option<String>,
}

fn meta(line: &Value) -> Option<Meta> {
    let (kind, p) = payload(line);
    if kind != "session_meta" {
        // Pre-wrapper rollouts lead with `{id, timestamp, instructions}`.
        let id = line.get("id").and_then(Value::as_str)?;
        line.get("timestamp")?;
        return Some(Meta {
            id: id.to_owned(),
            cwd: String::new(),
            branch: None,
        });
    }
    // A subagent's thread belongs to the thread that spawned it.
    let source = p.get("source");
    if source.is_some_and(|s| s.get("subagent").is_some())
        || p.get("thread_source").and_then(Value::as_str) == Some("subagent")
    {
        return None;
    }
    Some(Meta {
        id: p.get("id").and_then(Value::as_str)?.to_owned(),
        cwd: p
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        branch: p
            .pointer("/git/branch")
            .and_then(Value::as_str)
            .filter(|b| !b.is_empty())
            .map(str::to_owned),
    })
}

fn header(path: &Path, updated_at: i64) -> Option<CliSession> {
    let lines = head_lines(path).ok()?;
    let mut lines = lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok());
    let meta = meta(&lines.next()?)?;
    let mut cwd = meta.cwd;
    for line in lines {
        let (kind, p) = payload(&line);
        if cwd.is_empty() && kind == "turn_context" {
            cwd = p
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
        }
        if kind == "response_item"
            && let Some(text) = user_request(p)
        {
            if cwd.is_empty() {
                return None;
            }
            return Some(CliSession {
                harness: HarnessId::Codex,
                session_id: meta.id,
                cwd,
                title: title_of(&text),
                updated_at,
                branch: meta.branch,
                chat_id: None,
            });
        }
    }
    None
}

/// The text of a user `message` item the person typed.
fn user_request(item: &Value) -> Option<String> {
    if item.get("type").and_then(Value::as_str) != Some("message")
        || item.get("role").and_then(Value::as_str) != Some("user")
    {
        return None;
    }
    let text = content_text(item.get("content"))
        .into_iter()
        .filter(|t| !injected(t))
        .collect::<Vec<_>>()
        .join("\n\n");
    Some(text).filter(|t| !t.trim().is_empty())
}

fn content_text(content: Option<&Value>) -> Vec<String> {
    match content {
        Some(Value::String(text)) => vec![text.clone()],
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| {
                matches!(
                    b.get("type").and_then(Value::as_str),
                    Some("input_text" | "output_text" | "text")
                )
            })
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Context Codex put in a user message: one of its known context blocks,
/// any block wrapped whole in one tag (`<environment_context>…
/// </environment_context>`), or the AGENTS.md preamble.
fn injected(text: &str) -> bool {
    const KNOWN: [&str; 9] = [
        "# AGENTS.md instructions",
        "<environment_context>",
        "<user_instructions>",
        "<permissions instructions>",
        "<skills_instructions>",
        "<apps_instructions>",
        "<collaboration_mode>",
        "<user_shell_command>",
        "<turn_aborted>",
    ];
    let text = text.trim();
    if KNOWN.iter().any(|p| text.starts_with(p)) {
        return true;
    }
    let Some(rest) = text.strip_prefix('<') else {
        return false;
    };
    let Some(end) = rest.find('>') else {
        return false;
    };
    let tag = rest[..end].split_whitespace().next().unwrap_or("");
    !tag.is_empty()
        && tag
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '_' || c == '-')
        && text.ends_with(&format!("</{tag}>"))
}

/// Read thread `session_id` from `home`. `Ok(None)` when it isn't there.
pub fn load(home: &Path, session_id: &str, device_id: &str) -> Result<Option<Loaded>, String> {
    if session_id.is_empty()
        || !session_id
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '-')
    {
        return Err(format!("not a Codex thread id: {session_id}"));
    }
    let mut files = Vec::new();
    for dir in ["sessions", "archived_sessions"] {
        rollouts(&home.join(dir), 0, &mut files);
    }
    let Some((updated_at, path)) = files.into_iter().find(|(_, p)| {
        p.file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.ends_with(session_id))
    }) else {
        return Ok(None);
    };
    let session = header(&path, updated_at)
        .ok_or_else(|| "The thread has no conversation to resume".to_string())?;
    let mut builder = TranscriptBuilder::new(HarnessId::Codex, session_id, device_id);
    let mut model = None;
    super::for_each_line(&path, |line| {
        let Ok(line) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let at = line
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(rfc3339_ms)
            .unwrap_or(0);
        match payload(&line) {
            ("response_item", item) => read_item(&mut builder, item, at),
            ("turn_context", p) => {
                if let Some(m) = p.get("model").and_then(Value::as_str) {
                    model = Some(m.to_owned());
                }
            }
            _ => {}
        }
    })
    .map_err(|e| e.to_string())?;
    Ok(Some(Loaded {
        session,
        entries: builder.finish(),
        model,
    }))
}

fn read_item(b: &mut TranscriptBuilder, item: &Value, at: i64) {
    let s = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or("");
    match s("type") {
        "message" => match s("role") {
            "user" => {
                if let Some(text) = user_request(item) {
                    b.user(&text, at);
                }
            }
            "assistant" => {
                for text in content_text(item.get("content")) {
                    b.text(&text, at);
                }
            }
            _ => {} // developer and system: Codex's own instructions
        },
        "reasoning" => {
            if let Some(Value::Array(summary)) = item.get("summary") {
                for part in summary {
                    b.reasoning(part.get("text").and_then(Value::as_str).unwrap_or(""), at);
                }
            }
        }
        "function_call" => {
            let args: Value = serde_json::from_str(s("arguments")).unwrap_or(Value::Null);
            b.tool(s("call_id"), function_call(s("name"), &args), at);
        }
        "custom_tool_call" => {
            let call = match s("name") {
                "apply_patch" => ToolCall::ApplyPatch {
                    path: patched_files(s("input")).into_iter().next(),
                },
                name => ToolCall::Unknown {
                    name: name.to_owned(),
                    input: Some(Value::String(s("input").to_owned())),
                },
            };
            b.tool(s("call_id"), call, at);
        }
        "local_shell_call" => {
            let command = item
                .pointer("/action/command")
                .map(command_text)
                .unwrap_or_default();
            b.tool(s("call_id"), ToolCall::Exec { command }, at);
        }
        "web_search_call" => {
            let query = item
                .pointer("/action/query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            b.tool(s("id"), ToolCall::WebSearch { query }, at);
            b.tool_result(s("id"), "", false);
        }
        "function_call_output" | "custom_tool_call_output" | "local_shell_call_output" => {
            let output = match item.get("output") {
                Some(Value::String(text)) => text.clone(),
                Some(other) => other
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| content_text(Some(other)).join("\n")),
                None => String::new(),
            };
            b.tool_result(s("call_id"), &exec_output(&output), false);
        }
        _ => {}
    }
}

/// A Codex function call as a typed call.
fn function_call(name: &str, args: &Value) -> ToolCall {
    let s = |key: &str| args.get(key).and_then(Value::as_str).map(str::to_owned);
    match name {
        "exec_command" | "shell" | "shell_command" | "container.exec" | "local_shell" => {
            ToolCall::Exec {
                command: s("cmd")
                    .or_else(|| args.get("command").map(command_text))
                    .unwrap_or_default(),
            }
        }
        "apply_patch" => ToolCall::ApplyPatch {
            path: patched_files(&s("input").unwrap_or_default())
                .into_iter()
                .next(),
        },
        "update_plan" => ToolCall::Todo {
            items: args
                .get("plan")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|step| {
                    halterio_proto::TodoItem::new(
                        step.get("step").and_then(Value::as_str).unwrap_or_default(),
                        halterio_proto::TodoStatus::parse(
                            step.get("status")
                                .and_then(Value::as_str)
                                .unwrap_or_default(),
                        ),
                    )
                })
                .collect(),
        },
        _ => match name.split_once("__") {
            Some((server, tool)) if !server.is_empty() => ToolCall::Mcp {
                server: server.trim_start_matches("mcp__").to_owned(),
                tool: tool.to_owned(),
                input: (!args.is_null()).then(|| args.clone()),
            },
            _ => ToolCall::Unknown {
                name: name.to_owned(),
                input: (!args.is_null()).then(|| args.clone()),
            },
        },
    }
}

/// A command given as argv (`["bash", "-lc", "…"]`) or as a string.
fn command_text(command: &Value) -> String {
    match command {
        Value::String(text) => text.clone(),
        Value::Array(argv) => {
            let argv: Vec<&str> = argv.iter().filter_map(Value::as_str).collect();
            match argv.as_slice() {
                [shell, flag, script]
                    if flag.starts_with('-') && flag.contains('c') && shell.contains("sh") =>
                {
                    (*script).to_owned()
                }
                _ => argv.join(" "),
            }
        }
        _ => String::new(),
    }
}

/// `exec_command`'s output carries a header (chunk id, wall time, exit
/// code) before `Output:`: the output is what follows.
fn exec_output(text: &str) -> String {
    match text.split_once("\nOutput:\n") {
        Some((head, out))
            if head.contains("Process exited with code") || head.starts_with("Chunk ID") =>
        {
            out.to_owned()
        }
        _ => text.to_owned(),
    }
}

/// The files an `apply_patch` envelope touches.
pub(crate) fn patched_files(patch: &str) -> Vec<String> {
    patch
        .lines()
        .filter_map(|l| {
            ["*** Update File: ", "*** Add File: ", "*** Delete File: "]
                .iter()
                .find_map(|p| l.strip_prefix(p))
        })
        .map(|p| p.trim().to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_doc::{MessagePart, MessageRole};

    /// A thread codex-cli 0.167.0 wrote (`codex exec`, then `codex exec
    /// resume`): an `exec_command` call, its output, a reply, a second turn.
    /// Strings over 300 characters clipped.
    const RECORDED: &str = include_str!("../../tests/fixtures/session_import/codex-0.167.0.jsonl");
    const THREAD: &str = "01a1c02b-6259-7ad1-8c8e-ec2f50c0a8ed";

    fn home() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let day = dir.path().join("sessions/2026/11/09");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(
            day.join(format!("rollout-2026-11-09T11-57-11-{THREAD}.jsonl")),
            RECORDED,
        )
        .unwrap();
        dir
    }

    #[test]
    fn lists_the_recorded_thread_with_its_first_request() {
        let dir = home();
        let sessions = list(dir.path()).unwrap().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, THREAD);
        assert_eq!(sessions[0].cwd, "/home/user/rec/cproj");
        assert_eq!(sessions[0].title, "Please use a tool to write notes.txt");
        assert!(list(&dir.path().join("nowhere")).unwrap().is_none());
    }

    #[test]
    fn loads_the_recorded_transcript() {
        let dir = home();
        let loaded = load(dir.path(), THREAD, "dev").unwrap().unwrap();
        assert_eq!(loaded.model.as_deref(), Some("mock-model"));
        let roles: Vec<_> = loaded.entries.iter().map(|e| e.role).collect();
        assert_eq!(
            roles,
            [
                MessageRole::User,
                MessageRole::Assistant,
                MessageRole::User,
                MessageRole::Assistant
            ]
        );
        match &loaded.entries[1].parts[0] {
            MessagePart::Tool {
                call: ToolCall::Exec { command },
                output,
                resolved: true,
                ..
            } => {
                assert_eq!(command, "echo imported > notes.txt && cat notes.txt");
                assert_eq!(output.as_deref(), Some("imported"));
            }
            other => panic!("expected the exec_command call, got {other:?}"),
        }
        assert!(
            matches!(&loaded.entries[3].parts[0], MessagePart::Text { text, .. }
            if text == "Mock reply: I can see 2 user message(s) so far.")
        );
        assert!(load(dir.path(), "01a1c02b-0000", "dev").unwrap().is_none());
    }

    #[test]
    fn injected_context_and_shell_argv() {
        assert!(injected(
            "<environment_context>\n  <cwd>/x</cwd>\n</environment_context>"
        ));
        assert!(injected("<review_context>\nx\n</review_context>"));
        assert!(injected(
            "# AGENTS.md instructions for /x\n\n<INSTRUCTIONS>…"
        ));
        assert!(!injected("<div> is broken </div> in the header"));
        assert!(!injected("fix the build"));
        assert_eq!(
            command_text(&serde_json::json!(["bash", "-lc", "cargo test"])),
            "cargo test"
        );
        assert_eq!(command_text(&serde_json::json!(["ls", "-la"])), "ls -la");
        assert_eq!(
            patched_files("*** Begin Patch\n*** Update File: src/a.rs\n@@\n*** Add File: b.txt\n"),
            ["src/a.rs", "b.txt"]
        );
    }
}
