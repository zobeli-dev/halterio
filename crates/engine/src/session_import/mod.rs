//! Import sessions the agents' own CLIs started (plan Q10,
//! docs/design/quality-of-life.md §3.3).
//!
//! Claude Code, Codex and opencode each keep every conversation on disk.
//! [`list`] reads their stores (headers only: a long session's file runs to
//! hundreds of MB), [`load`] turns one conversation into transcript entries,
//! and [`import`] puts it in a new chat whose row names the native session,
//! so the chat's first run resumes it (`--resume`, `thread/resume`,
//! opencode's session id) through the engine's ordinary resume path. The CLI
//! and the app stay interchangeable: both write to the same native session.
//!
//! One file per CLI, each verified against files the real CLI wrote
//! (fixtures under `tests/fixtures/session_import/`):
//! - [`claude`]: `<config>/projects/<cwd-slug>/<session>.jsonl`
//!   (`CLAUDE_CONFIG_DIR`, else `~/.claude`), Claude Code 2.1.319.
//! - [`codex`]: `<home>/sessions/YYYY/MM/DD/rollout-*.jsonl` and
//!   `<home>/archived_sessions/` (`CODEX_HOME`, else `~/.codex`), codex-cli
//!   0.167.0.
//! - [`opencode`]: the SQLite store `<data>/opencode/opencode.db`
//!   (`XDG_DATA_HOME`, else `~/.local/share`), opencode 1.19.5. Read-only;
//!   the older JSON `storage/` tree (before opencode moved to SQLite) is not
//!   read.

pub mod claude;
pub mod codex;
pub mod opencode;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use halterio_doc::{
    MessagePart, MessageRole, MessageStatus, SessionMessageEntry, summarize_tool_output,
};
use halterio_proto::session_import::{CliSession, CliSessionSource, ListCliSessionsResponse};
use halterio_proto::{HarnessId, ToolCall};

/// Sessions listed per CLI at most: the newest ones.
pub const LIST_LIMIT: usize = 200;
/// Bytes read from a session file to find its header and first request.
const HEAD_BYTES: u64 = 1 << 20;
/// Longest title kept, in characters.
const TITLE_CHARS: usize = 120;

/// Where each CLI keeps its sessions on this device.
#[derive(Debug, Clone, Default)]
pub struct Stores {
    /// Claude Code config roots (each holds `projects/`).
    pub claude: Vec<PathBuf>,
    /// Codex homes (each holds `sessions/` and `archived_sessions/`).
    pub codex: Vec<PathBuf>,
    /// opencode databases.
    pub opencode: Vec<PathBuf>,
}

impl Stores {
    /// The stores the CLIs use with this process's environment: the same
    /// variables the CLIs read.
    pub fn from_env() -> Self {
        let home = std::env::home_dir().unwrap_or_default();
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let mut claude = vec![home.join(".claude")];
        if let Some(dir) = var("CLAUDE_CONFIG_DIR") {
            claude.insert(0, dir);
        }
        let mut codex = vec![home.join(".codex")];
        if let Some(dir) = var("CODEX_HOME") {
            codex.insert(0, dir);
        }
        let data = var("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local").join("share"));
        let mut opencode = vec![data.join("opencode").join("opencode.db")];
        let default = home.join(".local/share/opencode/opencode.db");
        if !opencode.contains(&default) {
            opencode.push(default);
        }
        for list in [&mut claude, &mut codex] {
            dedupe(list);
        }
        Self {
            claude,
            codex,
            opencode,
        }
    }
}

static STORES: std::sync::Mutex<Option<Stores>> = std::sync::Mutex::new(None);

/// The stores the RPCs read: [`Stores::from_env`] unless a test pointed
/// them elsewhere with [`set_stores`].
pub fn stores() -> Stores {
    STORES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .unwrap_or_else(Stores::from_env)
}

/// Point the RPCs at other stores (tests and fixtures).
#[doc(hidden)]
pub fn set_stores(stores: Option<Stores>) {
    *STORES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = stores;
}

fn dedupe(paths: &mut Vec<PathBuf>) {
    let mut seen = Vec::new();
    paths.retain(|p| {
        let key = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
        let fresh = !seen.contains(&key);
        seen.push(key);
        fresh
    });
}

/// Every CLI's sessions, newest first. `cwd` keeps those that ran in that
/// folder or below it. `owned` maps native session ids to the chats that
/// already hold them.
pub fn list(
    stores: &Stores,
    cwd: Option<&str>,
    owned: &HashMap<String, String>,
) -> ListCliSessionsResponse {
    let mut out = ListCliSessionsResponse::default();
    for root in &stores.claude {
        let dir = root.join("projects");
        collect(&mut out, HarnessId::ClaudeCode, &dir, claude::list(&dir));
    }
    for home in &stores.codex {
        collect(&mut out, HarnessId::Codex, home, codex::list(home));
    }
    for db in &stores.opencode {
        collect(&mut out, HarnessId::Opencode, db, opencode::list(db));
    }
    if let Some(cwd) = cwd.filter(|c| !c.is_empty()) {
        out.sessions.retain(|s| within(&s.cwd, cwd));
    }
    // The same session reached through two roots (a symlinked home) once.
    let mut seen = std::collections::HashSet::new();
    out.sessions
        .retain(|s| seen.insert((s.harness, s.session_id.clone())));
    for session in &mut out.sessions {
        session.chat_id = owned.get(&session.session_id).cloned();
    }
    out.sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    out
}

fn collect(
    out: &mut ListCliSessionsResponse,
    harness: HarnessId,
    path: &Path,
    found: Result<Option<Vec<CliSession>>, String>,
) {
    let path = path.to_string_lossy().into_owned();
    match found {
        Ok(Some(sessions)) => {
            out.sources.push(CliSessionSource {
                harness,
                path,
                found: true,
                error: None,
            });
            out.sessions.extend(sessions);
        }
        Ok(None) => out.sources.push(CliSessionSource {
            harness,
            path,
            found: false,
            error: None,
        }),
        Err(error) => {
            tracing::warn!(harness = harness.as_str(), %path, %error, "CLI session store unreadable");
            out.sources.push(CliSessionSource {
                harness,
                path,
                found: true,
                error: Some(error),
            });
        }
    }
}

/// Whether `path` is `root` or below it, however either is spelled.
fn within(path: &str, root: &str) -> bool {
    let norm = |p: &str| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| PathBuf::from(p))
            .components()
            .collect::<PathBuf>()
    };
    norm(path).starts_with(norm(root))
}

/// One CLI session read whole: its header and its transcript.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub session: CliSession,
    pub entries: Vec<SessionMessageEntry>,
    /// The model the session last ran, when the store says.
    pub model: Option<String>,
}

/// Find `session_id` in `harness`'s stores and read it.
pub fn load(
    stores: &Stores,
    harness: HarnessId,
    session_id: &str,
    device_id: &str,
) -> Result<Loaded, String> {
    let found = match harness {
        HarnessId::ClaudeCode => stores.claude.iter().find_map(|root| {
            claude::load(&root.join("projects"), session_id, device_id).transpose()
        }),
        HarnessId::Codex => stores
            .codex
            .iter()
            .find_map(|home| codex::load(home, session_id, device_id).transpose()),
        HarnessId::Opencode => stores
            .opencode
            .iter()
            .find_map(|db| opencode::load(db, session_id, device_id).transpose()),
        other => return Err(format!("{} sessions can't be imported", other.as_str())),
    };
    found.unwrap_or_else(|| {
        Err(format!(
            "No {} session {session_id} on this device",
            harness.as_str()
        ))
    })
}

/// A one-line title from a first request.
pub(crate) fn title_of(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    halterio_doc::clip_brief_text(line, TITLE_CHARS)
}

/// The first `HEAD_BYTES` of a file, as lines (a torn last line dropped).
pub(crate) fn head_lines(path: &Path) -> std::io::Result<Vec<String>> {
    use std::io::{BufRead, Read};
    let file = std::fs::File::open(path)?;
    let mut reader = std::io::BufReader::new(file.take(HEAD_BYTES));
    let mut lines = Vec::new();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        if buf.last() != Some(&b'\n') {
            break; // cut at HEAD_BYTES
        }
        lines.push(String::from_utf8_lossy(&buf).trim_end().to_owned());
    }
    Ok(lines)
}

/// Every line of a file, streamed (a torn last line is tolerated).
pub(crate) fn for_each_line(path: &Path, mut f: impl FnMut(&str)) -> std::io::Result<()> {
    use std::io::BufRead;
    let file = std::fs::File::open(path)?;
    let mut reader = std::io::BufReader::with_capacity(1 << 16, file);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            return Ok(());
        }
        f(String::from_utf8_lossy(&buf).trim_end());
    }
}

pub(crate) fn modified_ms(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64)
}

/// RFC 3339 → epoch millis.
pub(crate) fn rfc3339_ms(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// Builds transcript entries from a CLI's records in order: user requests
/// open a turn, everything the agent did until the next request is one
/// assistant entry, and a tool's result settles its call.
pub(crate) struct TranscriptBuilder {
    prefix: String,
    device_id: String,
    entries: Vec<SessionMessageEntry>,
    /// The assistant entry being filled, with its first and last record times.
    turn: Option<(Vec<MessagePart>, i64, i64)>,
    tool_ix: HashMap<String, usize>,
}

impl TranscriptBuilder {
    pub(crate) fn new(harness: HarnessId, session_id: &str, device_id: &str) -> Self {
        // Entry ids stay unique in the chat, and stable: importing the same
        // session twice writes the same ids.
        let short: String = session_id
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(12)
            .collect();
        Self {
            prefix: format!("cli-{}-{short}", harness.as_str()),
            device_id: device_id.to_owned(),
            entries: Vec::new(),
            turn: None,
            tool_ix: HashMap::new(),
        }
    }

    pub(crate) fn user(&mut self, text: &str, at: i64) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.close_turn();
        let id = format!("{}-{}", self.prefix, self.entries.len());
        self.entries.push(SessionMessageEntry {
            id: id.clone(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text {
                id: format!("{id}-t"),
                text: text.to_owned(),
            }],
            created_at: at,
            device_id: self.device_id.clone(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        });
    }

    fn parts(&mut self, at: i64) -> &mut Vec<MessagePart> {
        let turn = self.turn.get_or_insert_with(|| (Vec::new(), at, at));
        if at > 0 {
            if turn.1 == 0 {
                turn.1 = at;
            }
            turn.2 = turn.2.max(at);
        }
        &mut turn.0
    }

    pub(crate) fn text(&mut self, text: &str, at: i64) {
        if text.trim().is_empty() {
            return;
        }
        let parts = self.parts(at);
        if let Some(MessagePart::Text { text: tail, .. }) = parts.last_mut() {
            tail.push_str("\n\n");
            tail.push_str(text);
            return;
        }
        let id = format!("t{}", parts.len());
        parts.push(MessagePart::Text {
            id,
            text: text.to_owned(),
        });
    }

    pub(crate) fn reasoning(&mut self, text: &str, at: i64) {
        if text.trim().is_empty() {
            return;
        }
        let parts = self.parts(at);
        let id = format!("r{}", parts.len());
        parts.push(MessagePart::Reasoning {
            id,
            text: text.to_owned(),
        });
    }

    pub(crate) fn tool(&mut self, call_id: &str, call: ToolCall, at: i64) {
        let call = halterio_doc::sanitize_tool_call(&call);
        let parts = self.parts(at);
        let ix = parts.len();
        let id = if call_id.is_empty() {
            format!("tool{ix}")
        } else {
            call_id.to_owned()
        };
        parts.push(MessagePart::Tool {
            id: id.clone(),
            call,
            is_error: false,
            resolved: false,
            output: None,
            diff: None,
            output_ref: None,
            output_bytes: None,
            diff_ref: None,
            diff_stats: None,
            subagent_ref: None,
            subagent_status: None,
            subagent_tail: None,
        });
        if !call_id.is_empty() {
            self.tool_ix.insert(call_id.to_owned(), ix);
        }
    }

    /// Settle the call `call_id` with its output.
    pub(crate) fn tool_result(&mut self, call_id: &str, output: &str, is_error: bool) {
        let Some(&ix) = self.tool_ix.get(call_id) else {
            return;
        };
        let Some((parts, _, _)) = self.turn.as_mut() else {
            return;
        };
        if let Some(MessagePart::Tool {
            resolved,
            is_error: error,
            output: out,
            ..
        }) = parts.get_mut(ix)
        {
            *resolved = true;
            *error = is_error;
            *out = summarize_tool_output(output);
        }
    }

    fn close_turn(&mut self) {
        let Some((mut parts, started, ended)) = self.turn.take() else {
            return;
        };
        self.tool_ix.clear();
        // A call whose result never came was cut off with the session.
        for part in &mut parts {
            if let MessagePart::Tool { resolved, .. } = part {
                *resolved = true;
            }
        }
        if parts.is_empty() {
            return;
        }
        let id = format!("{}-{}", self.prefix, self.entries.len());
        self.entries.push(SessionMessageEntry {
            id,
            role: MessageRole::Assistant,
            parts,
            created_at: started,
            device_id: self.device_id.clone(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: (ended > started).then_some(ended - started),
        });
    }

    pub(crate) fn finish(mut self) -> Vec<SessionMessageEntry> {
        self.close_turn();
        self.entries
    }
}

/// The text of the last assistant reply, for the chat's preview line.
pub(crate) fn last_reply(entries: &[SessionMessageEntry]) -> Option<String> {
    entries
        .iter()
        .rev()
        .filter(|e| e.role == MessageRole::Assistant)
        .find_map(|e| {
            e.parts.iter().rev().find_map(|p| match p {
                MessagePart::Text { text, .. } if !text.trim().is_empty() => Some(text.clone()),
                _ => None,
            })
        })
}

/// What [`import`] needs from the engine.
pub struct ImportTarget<'a> {
    pub workspace: &'a crate::workspace_host::WorkspaceHost,
    pub doc_host: &'a crate::doc_host::DocHost,
}

/// Copy `loaded` into the new chat `chat_id`, whose row names the native
/// session so its first run resumes it. Idempotent by chat id: a retried
/// import answers with the chat it made. The transcript is written before
/// the row is published, so the chat never shows up empty.
pub fn import(
    target: ImportTarget<'_>,
    chat_id: &str,
    space_id: Option<&str>,
    loaded: Loaded,
) -> Result<halterio_proto::Chat, crate::EngineError> {
    use crate::EngineError;
    if let Some(existing) = target.workspace.chat(chat_id)? {
        if existing.harness_session_id.as_deref() == Some(loaded.session.session_id.as_str()) {
            return Ok(existing);
        }
        return Err(EngineError::Other("Chat id already exists".into()));
    }
    let space = match space_id {
        Some(id) => Some(
            target
                .workspace
                .space(id)?
                .ok_or_else(|| EngineError::Other(format!("no such project: {id}")))?,
        ),
        None => None,
    };
    let device_id = target.doc_host.device_id().to_owned();
    if let Some(space) = &space
        && space.device_id != device_id
    {
        return Err(EngineError::Other(
            "Import the session on the computer that ran it".into(),
        ));
    }
    let session = &loaded.session;
    let updated = chrono::DateTime::from_timestamp_millis(session.updated_at);
    let now = chrono::Utc::now();
    let chat = halterio_proto::Chat {
        id: chat_id.to_owned(),
        device_id: device_id.clone(),
        title: Some(session.title.clone()).filter(|t| !t.is_empty()),
        archived: false,
        // The CLI keys its sessions by folder: the chat runs where it ran.
        cwd: Some(session.cwd.clone()),
        branch: session.branch.clone(),
        checkout_id: None,
        source_context: None,
        config: Some(halterio_proto::ChatConfig {
            account: None,
            harness: session.harness,
            model: loaded.model.clone(),
            reasoning: None,
            model_options: serde_json::Map::new(),
            sandbox: halterio_proto::SandboxLevel::WorkspaceWrite,
        }),
        last_message_preview: last_reply(&loaded.entries).map(|t| title_of(&t)),
        last_message_at: updated.or(Some(now)),
        created_at: now,
        harness_session_id: Some(session.session_id.clone()),
        harness_session_cwd: Some(session.cwd.clone()),
        harness_session_harness: Some(session.harness.as_str().to_owned()),
        space_id: space.as_ref().map(|s| s.id.clone()),
        // Seen now: an import isn't news.
        last_seen_at: Some(now),
        room_gen: Some(2),
        parent_chat_id: None,
        continued_from: None,
        continued_to: None,
    };
    let doc = target.doc_host.open(chat_id)?;
    let existing: std::collections::HashSet<String> = doc
        .doc()
        .read_entries()
        .map_err(|e| EngineError::Other(e.to_string()))?
        .into_iter()
        .map(|e| e.id)
        .collect();
    for entry in loaded.entries.iter().filter(|e| !existing.contains(&e.id)) {
        doc.doc()
            .push_message(entry)
            .map_err(|e| EngineError::Other(e.to_string()))?;
    }
    target.doc_host.persist_fork(&doc)?;
    target.workspace.import_chat_row(&chat)?;
    Ok(chat)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_groups_the_agents_records_and_settles_tools() {
        let mut b = TranscriptBuilder::new(HarnessId::Codex, "01a1-c02b", "dev");
        b.user("Write notes", 1_000);
        b.reasoning("thinking", 1_100);
        b.tool(
            "call_1",
            ToolCall::Exec {
                command: "echo hi".into(),
            },
            1_200,
        );
        b.tool_result("call_1", "hi\n", false);
        b.tool(
            "call_2",
            ToolCall::Exec {
                command: "x".into(),
            },
            1_300,
        );
        b.text("Done.", 1_500);
        b.text("Anything else?", 1_600);
        b.user("  ", 1_700);
        let entries = b.finish();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "cli-codex-01a1c02b-0");
        assert_eq!(entries[1].role, MessageRole::Assistant);
        assert_eq!(entries[1].created_at, 1_100);
        assert_eq!(entries[1].duration_ms, Some(500));
        let parts = &entries[1].parts;
        assert_eq!(parts.len(), 4);
        assert!(
            matches!(&parts[1], MessagePart::Tool { resolved: true, output: Some(o), .. } if o == "hi")
        );
        // Cut off with the session: settled, without output.
        assert!(matches!(
            &parts[2],
            MessagePart::Tool {
                resolved: true,
                output: None,
                ..
            }
        ));
        assert!(
            matches!(&parts[3], MessagePart::Text { text, .. } if text == "Done.\n\nAnything else?")
        );
    }

    #[test]
    fn titles_are_the_first_line_clipped() {
        assert_eq!(title_of("\n  Fix the build \nplease"), "Fix the build");
        assert_eq!(title_of(&"x".repeat(200)).chars().count(), TITLE_CHARS + 1);
    }
}
