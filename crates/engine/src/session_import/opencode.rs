//! opencode's session store: the SQLite database
//! `<data>/opencode/opencode.db` (verified against opencode 1.19.5).
//!
//! `session` rows (`parent_id` set for a subagent's child session,
//! `time_archived` once archived), `message` rows whose `data` JSON carries
//! the role, times and model, and `part` rows (`data` JSON, ids sortable by
//! time) with the content: `text` (`synthetic` when opencode wrote it),
//! `reasoning`, `tool` (`callID`, `tool`, `state.{status,input,output,error}`),
//! plus bookkeeping (`step-start`, `step-finish`, `patch`, `snapshot`).
//! Opened read-only: opencode may be running.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::Value;

use halterio_proto::HarnessId;
use halterio_proto::session_import::CliSession;

use super::{Loaded, TranscriptBuilder, title_of};

fn open(db: &Path) -> Result<Option<Connection>, String> {
    if !db.is_file() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| e.to_string())?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(2));
    Ok(Some(conn))
}

/// Build a database from an `sqlite3 .dump` (fixtures and tests).
#[doc(hidden)]
pub fn create_from_dump(db: &Path, sql: &str) -> Result<(), String> {
    Connection::open(db)
        .and_then(|conn| conn.execute_batch(sql))
        .map_err(|e| e.to_string())
}

/// The newest top-level sessions in `db`. `Ok(None)` when there is no
/// database.
pub fn list(db: &Path) -> Result<Option<Vec<CliSession>>, String> {
    let Some(conn) = open(db)? else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare(
            "SELECT id, directory, title, time_updated FROM session \
             WHERE parent_id IS NULL AND time_archived IS NULL \
             ORDER BY time_updated DESC LIMIT ?1",
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<(String, String, String, i64)> = stmt
        .query_map(params![super::LIST_LIMIT as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    let mut sessions = Vec::new();
    for (id, directory, title, updated_at) in rows {
        let Some(first) = first_request(&conn, &id) else {
            continue; // never prompted: nothing to resume
        };
        let title = if first.is_empty() { title } else { first };
        sessions.push(CliSession {
            harness: HarnessId::Opencode,
            session_id: id,
            cwd: directory,
            title: title_of(&title),
            updated_at,
            branch: None,
            chat_id: None,
        });
    }
    Ok(Some(sessions))
}

/// The session's first user text, `None` when it has no user message.
fn first_request(conn: &Connection, session: &str) -> Option<String> {
    let message: String = conn
        .query_row(
            "SELECT id FROM message WHERE session_id = ?1 \
             AND json_extract(data, '$.role') = 'user' \
             ORDER BY time_created, id LIMIT 1",
            params![session],
            |r| r.get(0),
        )
        .optional()
        .ok()??;
    let mut stmt = conn
        .prepare("SELECT data FROM part WHERE message_id = ?1 ORDER BY id")
        .ok()?;
    let texts: Vec<String> = stmt
        .query_map(params![message], |r| r.get::<_, String>(0))
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|data| serde_json::from_str::<Value>(&data).ok())
        .filter_map(|part| user_text(&part))
        .collect();
    Some(texts.join("\n\n"))
}

/// A user `text` part the person wrote (not one opencode added).
fn user_text(part: &Value) -> Option<String> {
    let flag = |key| part.get(key).and_then(Value::as_bool).unwrap_or(false);
    (part.get("type").and_then(Value::as_str) == Some("text")
        && !flag("synthetic")
        && !flag("ignored"))
    .then(|| {
        part.get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    })
    .filter(|t| !t.trim().is_empty())
}

/// Read session `session_id` from `db`. `Ok(None)` when it isn't there.
pub fn load(db: &Path, session_id: &str, device_id: &str) -> Result<Option<Loaded>, String> {
    if session_id.is_empty()
        || !session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(format!("not an opencode session id: {session_id}"));
    }
    let Some(conn) = open(db)? else {
        return Ok(None);
    };
    let row: Option<(String, String, i64)> = conn
        .query_row(
            "SELECT directory, title, time_updated FROM session WHERE id = ?1",
            params![session_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((cwd, title, updated_at)) = row else {
        return Ok(None);
    };
    let first = first_request(&conn, session_id)
        .ok_or_else(|| "The session has no conversation to resume".to_string())?;
    let session = CliSession {
        harness: HarnessId::Opencode,
        session_id: session_id.to_owned(),
        cwd,
        title: title_of(if first.is_empty() { &title } else { &first }),
        updated_at,
        branch: None,
        chat_id: None,
    };
    let mut stmt = conn
        .prepare(
            "SELECT m.id, m.time_created, m.data, p.data FROM message m \
             LEFT JOIN part p ON p.message_id = m.id \
             WHERE m.session_id = ?1 ORDER BY m.time_created, m.id, p.id",
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<(String, i64, String, Option<String>)> = stmt
        .query_map(params![session_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    let mut builder = TranscriptBuilder::new(HarnessId::Opencode, session_id, device_id);
    let mut model = None;
    let mut current: Option<String> = None;
    let mut user_texts: Vec<String> = Vec::new();
    let mut user_at = 0;
    for (message_id, created, message, part) in rows {
        let message: Value = serde_json::from_str(&message).unwrap_or(Value::Null);
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if current.as_deref() != Some(message_id.as_str()) {
            // A user message is whole once its parts are read.
            if !user_texts.is_empty() {
                builder.user(&user_texts.join("\n\n"), user_at);
                user_texts.clear();
            }
            current = Some(message_id.clone());
            if role == "assistant"
                && let (Some(provider), Some(m)) = (
                    message.get("providerID").and_then(Value::as_str),
                    message.get("modelID").and_then(Value::as_str),
                )
            {
                model = Some(format!("{provider}/{m}"));
            }
        }
        let Some(part) = part.and_then(|p| serde_json::from_str::<Value>(&p).ok()) else {
            continue;
        };
        let at = part
            .pointer("/time/start")
            .and_then(Value::as_i64)
            .unwrap_or(created);
        match role {
            "user" => {
                if let Some(text) = user_text(&part) {
                    user_texts.push(text);
                    user_at = created;
                }
            }
            "assistant" => read_part(&mut builder, &part, at),
            _ => {}
        }
    }
    if !user_texts.is_empty() {
        builder.user(&user_texts.join("\n\n"), user_at);
    }
    Ok(Some(Loaded {
        session,
        entries: builder.finish(),
        model,
    }))
}

fn read_part(b: &mut TranscriptBuilder, part: &Value, at: i64) {
    let s = |key: &str| part.get(key).and_then(Value::as_str).unwrap_or("");
    match s("type") {
        "text"
            if !part
                .get("synthetic")
                .and_then(Value::as_bool)
                .unwrap_or(false) =>
        {
            b.text(s("text"), at);
        }
        "reasoning" => b.reasoning(s("text"), at),
        "tool" => {
            let state = part.get("state").cloned().unwrap_or(Value::Null);
            let input = state.get("input").cloned().unwrap_or(Value::Null);
            let call_id = s("callID");
            b.tool(
                call_id,
                halterio_harness::opencode::tool_call(s("tool"), &input),
                at,
            );
            match state.get("status").and_then(Value::as_str) {
                Some("completed") => {
                    let output = state.get("output").and_then(Value::as_str).unwrap_or("");
                    b.tool_result(call_id, output, false);
                }
                Some("error") => {
                    let error = state.get("error").and_then(Value::as_str).unwrap_or("");
                    b.tool_result(call_id, error, true);
                }
                _ => {}
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_doc::{MessagePart, MessageRole};
    use halterio_proto::ToolCall;

    /// `sqlite3 opencode.db .dump project session message part` of a
    /// session opencode 1.19.5 wrote (`opencode run`, then `opencode run
    /// --session`): a `bash` call, its output, a reply, a second turn.
    const RECORDED: &str = include_str!("../../tests/fixtures/session_import/opencode-1.19.5.sql");
    const SESSION: &str = "ses_e3fd4455affeV9XcP98idDG6B9";

    fn db() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(RECORDED)
            .unwrap();
        (dir, path)
    }

    #[test]
    fn lists_the_recorded_session_with_its_first_request() {
        let (_dir, path) = db();
        let sessions = list(&path).unwrap().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, SESSION);
        assert_eq!(sessions[0].cwd, "/home/user/rec/oproj");
        // `opencode run` stored the prompt with its quotes.
        assert_eq!(
            sessions[0].title,
            "\"Please use a tool to write notes.txt\""
        );
        assert!(list(&path.with_file_name("none.db")).unwrap().is_none());
    }

    #[test]
    fn loads_the_recorded_transcript() {
        let (_dir, path) = db();
        let loaded = load(&path, SESSION, "dev").unwrap().unwrap();
        assert_eq!(loaded.model.as_deref(), Some("mock/mock-model"));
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
        // Two assistant messages (the tool step, then the reply) are one turn.
        let parts = &loaded.entries[1].parts;
        match &parts[0] {
            MessagePart::Tool {
                call: ToolCall::Exec { command },
                output,
                resolved: true,
                ..
            } => {
                assert_eq!(command, "echo imported > notes.txt && cat notes.txt");
                assert_eq!(output.as_deref(), Some("imported"));
            }
            other => panic!("expected the bash call, got {other:?}"),
        }
        assert!(matches!(&parts[1], MessagePart::Text { text, .. }
            if text == "Wrote notes.txt. Should I also add a test for it?"));
        assert!(load(&path, "ses_missing", "dev").unwrap().is_none());
        assert!(load(&path, "x'; DROP", "dev").is_err());
    }
}
