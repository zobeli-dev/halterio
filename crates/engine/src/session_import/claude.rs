//! Claude Code's session store: one JSONL file per session at
//! `<config>/projects/<cwd-slug>/<session-id>.jsonl`, appended as the
//! session runs (verified against Claude Code 2.1.319).
//!
//! The conversation is the `user` and `assistant` records; everything else
//! (queue operations, attachments, API request records, cost and mode
//! state) is bookkeeping. An assistant message is written one record per
//! content block (`text`, `thinking`, `tool_use`); a tool's result rides the
//! next `user` record as a `tool_result` block. `isSidechain` records are a
//! subagent's own conversation and `isMeta` ones are CLI-injected context.

use std::path::{Path, PathBuf};

use serde_json::Value;

use halterio_proto::HarnessId;
use halterio_proto::session_import::CliSession;

use super::{Loaded, TranscriptBuilder, head_lines, modified_ms, rfc3339_ms, title_of};

/// The newest sessions under `projects`, headers only. `Ok(None)` when the
/// store doesn't exist.
pub fn list(projects: &Path) -> Result<Option<Vec<CliSession>>, String> {
    let dirs = match std::fs::read_dir(projects) {
        Ok(dirs) => dirs,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.to_string()),
    };
    let mut files: Vec<(i64, PathBuf)> = Vec::new();
    for dir in dirs.flatten() {
        let Ok(entries) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if session_id_of(&path).is_some() {
                files.push((modified_ms(&path), path));
            }
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    let sessions = files
        .into_iter()
        .filter_map(|(updated_at, path)| header(&path, updated_at))
        .take(super::LIST_LIMIT)
        .collect();
    Ok(Some(sessions))
}

/// A session file's id: its stem, when it is one (`agent-*.jsonl` are the
/// old sidechain files of a session's subagents).
fn session_id_of(path: &Path) -> Option<&str> {
    if path.extension()? != "jsonl" {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    (!stem.starts_with("agent-") && valid_id(stem)).then_some(stem)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn header(path: &Path, updated_at: i64) -> Option<CliSession> {
    let session_id = session_id_of(path)?.to_owned();
    let mut cwd = None;
    let mut branch = None;
    for line in head_lines(path).ok()? {
        let Ok(record) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if cwd.is_none() {
            cwd = str_at(&record, "cwd");
        }
        if branch.is_none() {
            branch = str_at(&record, "gitBranch").filter(|b| b != "HEAD");
        }
        if let Some(text) = user_request(&record) {
            return Some(CliSession {
                harness: HarnessId::ClaudeCode,
                session_id,
                cwd: cwd.or_else(|| str_at(&record, "cwd"))?,
                title: title_of(&text),
                updated_at,
                branch,
                chat_id: None,
            });
        }
    }
    None // no conversation in it: nothing to resume
}

fn str_at(record: &Value, key: &str) -> Option<String> {
    record
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// The text of a `user` record the person typed, `None` for anything else.
fn user_request(record: &Value) -> Option<String> {
    if record.get("type").and_then(Value::as_str) != Some("user") || skipped(record) {
        return None;
    }
    let text = match record.pointer("/message/content")? {
        Value::String(text) => user_text(text)?,
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .filter_map(user_text)
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => return None,
    };
    Some(text).filter(|t| !t.trim().is_empty())
}

/// Records that aren't the main conversation.
fn skipped(record: &Value) -> bool {
    let flag = |key| record.get(key).and_then(Value::as_bool).unwrap_or(false);
    flag("isSidechain") || flag("isMeta") || flag("isCompactSummary")
}

/// A user text block as the person wrote it: CLI-injected context dropped,
/// a slash command shown as typed.
fn user_text(text: &str) -> Option<String> {
    let trimmed = text.trim_start();
    if let Some(name) = between(trimmed, "<command-name>", "</command-name>") {
        let args = between(trimmed, "<command-args>", "</command-args>").unwrap_or_default();
        return Some(format!("{name} {args}").trim().to_owned());
    }
    let injected = [
        "<system-reminder>",
        "<local-command-",
        "<command-message>",
        "<user-prompt-submit-hook>",
        "[Request interrupted",
        "Caveat: The messages below were generated",
    ];
    (!injected.iter().any(|p| trimmed.starts_with(p))).then(|| text.to_owned())
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let end = text[start..].find(close)? + start;
    Some(text[start..end].trim())
}

/// Read session `session_id` under `projects`. `Ok(None)` when it isn't
/// there.
pub fn load(projects: &Path, session_id: &str, device_id: &str) -> Result<Option<Loaded>, String> {
    if !valid_id(session_id) {
        return Err(format!("not a Claude Code session id: {session_id}"));
    }
    let Ok(dirs) = std::fs::read_dir(projects) else {
        return Ok(None);
    };
    let Some(path) = dirs
        .flatten()
        .map(|d| d.path().join(format!("{session_id}.jsonl")))
        .find(|p| p.is_file())
    else {
        return Ok(None);
    };
    let session = header(&path, modified_ms(&path))
        .ok_or_else(|| "The session has no conversation to resume".to_string())?;
    let mut builder = TranscriptBuilder::new(HarnessId::ClaudeCode, session_id, device_id);
    let mut model = None;
    super::for_each_line(&path, |line| {
        if let Ok(record) = serde_json::from_str::<Value>(line) {
            read_record(&mut builder, &mut model, &record);
        }
    })
    .map_err(|e| e.to_string())?;
    Ok(Some(Loaded {
        session,
        entries: builder.finish(),
        model,
    }))
}

fn read_record(b: &mut TranscriptBuilder, model: &mut Option<String>, record: &Value) {
    if skipped(record) {
        return;
    }
    let at = record
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(rfc3339_ms)
        .unwrap_or(0);
    match record.get("type").and_then(Value::as_str) {
        Some("user") => {
            let content = record.pointer("/message/content");
            if let Some(Value::Array(blocks)) = content {
                for block in blocks {
                    if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                        let id = block
                            .get("tool_use_id")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let error = block
                            .get("is_error")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        b.tool_result(id, &result_text(block.get("content")), error);
                    }
                }
            }
            if let Some(text) = user_request(record) {
                b.user(&text, at);
            }
        }
        Some("assistant") => {
            if let Some(m) = record.pointer("/message/model").and_then(Value::as_str)
                && !m.starts_with('<')
            {
                *model = Some(m.to_owned());
            }
            let Some(Value::Array(blocks)) = record.pointer("/message/content") else {
                return;
            };
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        b.text(block.get("text").and_then(Value::as_str).unwrap_or(""), at);
                    }
                    Some("thinking") => {
                        b.reasoning(
                            block.get("thinking").and_then(Value::as_str).unwrap_or(""),
                            at,
                        );
                    }
                    Some("tool_use") => {
                        let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
                        let input = block.get("input").cloned().unwrap_or(Value::Null);
                        let call = halterio_harness::claude::decode_tool_use(name, &input);
                        b.tool(
                            block.get("id").and_then(Value::as_str).unwrap_or(""),
                            call,
                            at,
                        );
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// A `tool_result` block's content as text.
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_doc::{MessagePart, MessageRole};
    use halterio_proto::ToolCall;

    /// A session Claude Code 2.1.319 wrote: a tool call (Bash), its result,
    /// a reply, then a second turn after `claude -p --resume`. Long strings
    /// clipped and request-shape records dropped to keep it small.
    const RECORDED: &str = include_str!("../../tests/fixtures/session_import/claude-2.1.319.jsonl");
    const SESSION: &str = "5eec66ef-3321-4ba8-bbf8-ee99d739e97e";

    fn store() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("projects/-home-user-rec-proj");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(format!("{SESSION}.jsonl")), RECORDED).unwrap();
        // A subagent's old sidechain file and an empty session: never listed.
        std::fs::write(project.join("agent-1234.jsonl"), RECORDED).unwrap();
        std::fs::write(
            project.join("00000000-0000-0000-0000-000000000000.jsonl"),
            "{\"type\":\"queue-operation\"}\n",
        )
        .unwrap();
        dir
    }

    #[test]
    fn lists_the_recorded_session_with_its_first_request() {
        let dir = store();
        let sessions = list(&dir.path().join("projects")).unwrap().unwrap();
        assert_eq!(sessions.len(), 1, "{sessions:?}");
        let s = &sessions[0];
        assert_eq!(s.session_id, SESSION);
        assert_eq!(s.cwd, "/home/user/rec/proj");
        assert_eq!(s.title, "Please use a tool to write notes.txt");
        assert_eq!(s.branch.as_deref(), Some("master"));
        assert!(s.updated_at > 0);
        assert!(list(&dir.path().join("nowhere")).unwrap().is_none());
    }

    #[test]
    fn loads_the_recorded_transcript() {
        let dir = store();
        let loaded = load(&dir.path().join("projects"), SESSION, "dev")
            .unwrap()
            .unwrap();
        assert_eq!(loaded.model.as_deref(), Some("claude-sonnet-4-5"));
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
        let first = &loaded.entries[1].parts;
        match &first[0] {
            MessagePart::Tool {
                call: ToolCall::Exec { command },
                resolved,
                output,
                ..
            } => {
                assert_eq!(command, "echo imported > notes.txt && cat notes.txt");
                assert!(resolved);
                assert_eq!(output.as_deref(), Some("imported"));
            }
            other => panic!("expected the Bash call, got {other:?}"),
        }
        assert!(matches!(&first[1], MessagePart::Text { text, .. }
            if text == "Wrote notes.txt. Should I also add a test for it?"));
        assert!(
            matches!(&loaded.entries[2].parts[0], MessagePart::Text { text, .. }
            if text == "And a second question?")
        );
        assert!(
            load(&dir.path().join("projects"), "missing", "dev")
                .unwrap()
                .is_none()
        );
        assert!(load(&dir.path().join("projects"), "../x", "dev").is_err());
    }

    #[test]
    fn injected_context_is_not_a_request() {
        assert_eq!(user_text("<system-reminder>x</system-reminder>"), None);
        assert_eq!(user_text("[Request interrupted by user]"), None);
        assert_eq!(
            user_text(
                "<command-message>review</command-message>\n<command-name>/review</command-name>\n<command-args>42</command-args>"
            )
            .as_deref(),
            Some("/review 42")
        );
        assert_eq!(user_text("fix it").as_deref(), Some("fix it"));
    }
}
