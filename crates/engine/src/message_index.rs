//! Message search (IM5, docs/design/message-search.md): an SQLite FTS5 index
//! of the user and assistant text of every session whose snapshot this
//! engine holds, answering `SearchMessages`.
//!
//! - The index lives in its own file, `search.db` beside `docs.sqlite3`. It
//!   is a cache: deleting it, or a schema change, rebuilds it from the
//!   snapshots.
//! - It costs no memory while idle: a connection is opened per operation and
//!   closed after it, so pages stay on disk.
//! - Only text parts of user and assistant messages go in, never tool output,
//!   reasoning or system rows.
//! - A session is indexed when its run goes idle (the sessions watch), from
//!   its live doc when it's open here, else from its snapshot. Nothing happens
//!   on the 1 s snapshot flushes.
//! - At start, after a pause so boot isn't slowed, every session whose
//!   snapshot changed since it was indexed is indexed again, one at a time on
//!   the blocking pool (the backfill). The snapshot's `saved_at` is the
//!   stamp that says whether it changed.
//! - [`crate::DocHost::purge_chat`] removes a session's rows. A session in
//!   the trash keeps them (a restore brings it back findable) but isn't
//!   returned: results are limited to the workspace's sessions.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use halterio_doc::{MessagePart, MessageRole, SessionDoc, SessionMessageEntry};
use halterio_proto::message_search::{MAX_LIMIT, MessageAuthor, MessageSearchHit};
use halterio_proto::{Session, SessionStatus};
use halterio_sync::DocsStore;
use rusqlite::{Connection, OptionalExtension, params};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::doc_host::DocHost;
use crate::workspace_host::WorkspaceHost;

/// The index file, in the profile's store root.
pub const FILE: &str = "search.db";
/// Bumped when the schema or what goes in changes: the file is rebuilt.
const SCHEMA_VERSION: i64 = 1;
/// The text kept of one message. Longer ones are cut, on a char boundary.
const MAX_MESSAGE_BYTES: usize = 32 * 1024;
/// Boot settles first (registry load, room joins, the first paint).
/// `HALTERIO_MESSAGE_INDEX_DELAY_MS` changes it (tests, benchmarks).
const BACKFILL_DELAY: Duration = Duration::from_secs(10);
/// A run's last snapshot lands within the 1 s flush; index after it.
const IDLE_DELAY: Duration = Duration::from_secs(2);
/// Matching messages looked at per query, to pick each session's best.
const MAX_ROWS: i64 = 1000;
const DEFAULT_LIMIT: u16 = 20;
/// FTS5 snippet markers, never in message text the index keeps.
const OPEN: char = '\u{2}';
const CLOSE: char = '\u{3}';

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub struct MessageIndex {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    docs: Arc<DocsStore>,
    /// One operation at a time; each opens its own connection.
    busy: Mutex<()>,
    backfilling: AtomicBool,
    shutdown: CancellationToken,
}

/// What the engine's loop needs to find sessions and their docs.
pub struct Sources {
    pub workspace: WorkspaceHost,
    pub doc_host: DocHost,
    /// The sessions this engine runs (`SessionsEngine::watch_sessions`).
    /// Another computer's sessions are indexed from their snapshots at the
    /// next start.
    pub sessions: watch::Receiver<Vec<Session>>,
}

impl MessageIndex {
    /// The index at `store_root`, idle: [`Self::start`] runs the backfill and
    /// follows runs.
    pub fn new(store_root: &Path, docs: Arc<DocsStore>) -> Self {
        Self {
            inner: Arc::new(Inner {
                path: store_root.join(FILE),
                docs,
                busy: Mutex::new(()),
                backfilling: AtomicBool::new(false),
                shutdown: CancellationToken::new(),
            }),
        }
    }

    /// Start the backfill and the loop that indexes sessions as their runs
    /// go idle. Needs a Tokio runtime.
    pub fn start(&self, sources: Sources) {
        self.inner.backfilling.store(true, Ordering::Release);
        tokio::spawn(self.clone().run(sources));
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    /// The backfill hasn't finished: results may be missing sessions.
    pub fn indexing(&self) -> bool {
        self.inner.backfilling.load(Ordering::Acquire)
    }

    async fn run(self, sources: Sources) {
        let Sources {
            workspace,
            doc_host,
            mut sessions,
        } = sources;
        let shutdown = self.inner.shutdown.clone();
        let delay = std::env::var("HALTERIO_MESSAGE_INDEX_DELAY_MS")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .map_or(BACKFILL_DELAY, Duration::from_millis);
        tokio::select! {
            () = shutdown.cancelled() => return,
            () = tokio::time::sleep(delay) => {}
        }
        // Runs that end during the backfill are picked up by the loop below,
        // which starts from the sessions as they are then.
        let (mut working, mut ended) = {
            let sessions = sessions.borrow_and_update();
            (working_chats(&sessions), turn_ends(&sessions))
        };
        let started = Instant::now();
        let chats: Vec<String> = workspace
            .watch_chats()
            .borrow()
            .iter()
            .map(|chat| chat.id.clone())
            .collect();
        let mut indexed = 0usize;
        for chat_id in &chats {
            if shutdown.is_cancelled() {
                return;
            }
            let index = self.clone();
            let id = chat_id.clone();
            match tokio::task::spawn_blocking(move || index.index_snapshot(&id)).await {
                Ok(Ok(true)) => indexed += 1,
                Ok(Ok(false)) => {}
                Ok(Err(error)) => {
                    tracing::warn!(chat = %chat_id, %error, "message index: couldn't index a session")
                }
                Err(error) => tracing::warn!(%error, "message index: backfill task failed"),
            }
        }
        // Sessions gone from this replica while it was away (deleted for good
        // on another device) leave no rows behind. Only once the replica has
        // heard the account, so a partial chat list removes nothing.
        if workspace.in_sync() {
            let mut keep: HashSet<String> = chats.into_iter().collect();
            keep.extend(
                workspace
                    .trashed_sessions()
                    .into_iter()
                    .map(|row| row.session_id),
            );
            let index = self.clone();
            let _ = tokio::task::spawn_blocking(move || index.retain(&keep)).await;
        }
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        if indexed > 0 {
            // Imported snapshots free many small blocks; glibc keeps them
            // mapped unless asked to give them back.
            // SAFETY: malloc_trim only walks the allocator's own arenas.
            unsafe {
                libc::malloc_trim(0);
            }
        }
        self.inner.backfilling.store(false, Ordering::Release);
        tracing::info!(
            indexed,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "message index: backfill done"
        );

        let mut due: HashMap<String, tokio::time::Instant> = HashMap::new();
        loop {
            let next = due.values().min().copied();
            tokio::select! {
                () = shutdown.cancelled() => return,
                changed = sessions.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let (now, now_ended) = {
                        let sessions = sessions.borrow_and_update();
                        (working_chats(&sessions), turn_ends(&sessions))
                    };
                    let at = tokio::time::Instant::now() + IDLE_DELAY;
                    for chat_id in working.difference(&now) {
                        due.insert(chat_id.clone(), at);
                    }
                    // A turn that started and ended between two looks (the
                    // watch keeps only the latest list) left a new end mark.
                    for (chat_id, end) in &now_ended {
                        if !now.contains(chat_id) && ended.get(chat_id) != Some(end) {
                            due.insert(chat_id.clone(), at);
                        }
                    }
                    // A run that started again waits for its own end.
                    due.retain(|chat_id, _| !now.contains(chat_id));
                    working = now;
                    ended = now_ended;
                }
                () = sleep_until(next) => {
                    let now = tokio::time::Instant::now();
                    let ready: Vec<String> = due
                        .iter()
                        .filter(|(_, at)| **at <= now)
                        .map(|(chat_id, _)| chat_id.clone())
                        .collect();
                    for chat_id in ready {
                        due.remove(&chat_id);
                        // Deleted in the meantime: nothing to index.
                        if workspace.chat(&chat_id).ok().flatten().is_none() {
                            continue;
                        }
                        let index = self.clone();
                        let live = doc_host.live_doc(&chat_id);
                        let from_live = live.is_some();
                        let id = chat_id.clone();
                        let started = Instant::now();
                        let result = tokio::task::spawn_blocking(move || match live {
                            Some(doc) => index.index_doc(&id, &doc).map(|()| true),
                            None => index.index_snapshot(&id),
                        })
                        .await;
                        match result {
                            Ok(Err(error)) => {
                                tracing::warn!(chat = %chat_id, %error, "message index: couldn't index a session")
                            }
                            _ => tracing::debug!(
                                chat = %chat_id,
                                from_live,
                                elapsed_us = started.elapsed().as_micros() as u64,
                                "message index: indexed a session"
                            ),
                        }
                    }
                }
            }
        }
    }

    /// Index `chat_id` from its stored snapshot when the snapshot changed
    /// since it was last indexed. `Ok(true)` when it was (re)indexed.
    pub fn index_snapshot(&self, chat_id: &str) -> Result<bool, String> {
        let Some(stamp) = self
            .inner
            .docs
            .snapshot_saved_at(chat_id)
            .map_err(|e| e.to_string())?
        else {
            return Ok(false);
        };
        if self.stamp(chat_id)? == Some(stamp) {
            return Ok(false);
        }
        let Some(stored) = self
            .inner
            .docs
            .load_stored(chat_id)
            .map_err(|e| e.to_string())?
        else {
            return Ok(false);
        };
        let raw = stored.open()?.doc;
        drop(stored);
        let entries = SessionDoc::from_doc(raw)
            .read_entries()
            .map_err(|e| e.to_string())?;
        self.replace(chat_id, stamp, &entries)?;
        Ok(true)
    }

    /// Index `chat_id` from its live doc. The stamp is read first, so a
    /// snapshot saved while this reads is indexed again at the next start
    /// rather than marked as indexed.
    pub fn index_doc(&self, chat_id: &str, doc: &SessionDoc) -> Result<(), String> {
        let stamp = self
            .inner
            .docs
            .snapshot_saved_at(chat_id)
            .map_err(|e| e.to_string())?
            .unwrap_or(0);
        let entries = doc.read_entries().map_err(|e| e.to_string())?;
        self.replace(chat_id, stamp, &entries)
    }

    /// Make `chat_id`'s rows `entries`' text. Messages already indexed with
    /// the same text stay; only new, changed and removed ones are written, so
    /// a turn's end costs that turn, not the whole session.
    pub fn replace(
        &self,
        chat_id: &str,
        stamp: i64,
        entries: &[SessionMessageEntry],
    ) -> Result<(), String> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            {
                // (entry id, fingerprint) → rowid of what is indexed now.
                let mut old: HashMap<(String, i64), i64> = HashMap::new();
                let mut rows =
                    tx.prepare("SELECT entry_id, hash, row FROM chat_rows WHERE chat_id = ?1")?;
                for row in rows.query_map(params![chat_id], |row| {
                    Ok(((row.get(0)?, row.get(1)?), row.get(2)?))
                })? {
                    let (key, rowid) = row?;
                    old.insert(key, rowid);
                }
                let mut insert = tx.prepare(
                    "INSERT INTO messages (text, chat_id, entry_id, role, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?;
                let mut owned = tx.prepare(
                    "INSERT INTO chat_rows (chat_id, row, entry_id, hash) VALUES (?1, ?2, ?3, ?4)",
                )?;
                for entry in entries {
                    let Some((role, text)) = searchable(entry) else {
                        continue;
                    };
                    let hash = fingerprint(role, &text, entry.created_at);
                    if old.remove(&(entry.id.clone(), hash)).is_some() {
                        continue;
                    }
                    let row =
                        insert.insert(params![text, chat_id, entry.id, role, entry.created_at])?;
                    owned.execute(params![chat_id, row, entry.id, hash])?;
                }
                // What is left was edited, cut or forked away.
                let mut gone = tx.prepare("DELETE FROM messages WHERE rowid = ?1")?;
                let mut unowned = tx.prepare("DELETE FROM chat_rows WHERE row = ?1")?;
                for rowid in old.into_values() {
                    gone.execute(params![rowid])?;
                    unowned.execute(params![rowid])?;
                }
            }
            tx.execute(
                "INSERT INTO indexed (chat_id, stamp) VALUES (?1, ?2)
                 ON CONFLICT(chat_id) DO UPDATE SET stamp = excluded.stamp",
                params![chat_id, stamp],
            )?;
            tx.commit()
        })
    }

    /// Drop `chat_id`'s rows (the session is gone for good).
    pub fn forget(&self, chat_id: &str) {
        if let Err(error) = self.with_conn(|conn| {
            let tx = conn.transaction()?;
            delete_rows(&tx, chat_id)?;
            tx.execute("DELETE FROM indexed WHERE chat_id = ?1", params![chat_id])?;
            tx.commit()
        }) {
            tracing::warn!(chat = %chat_id, %error, "message index: couldn't remove a session");
        }
    }

    /// [`Self::forget`] off the caller's thread when there is a runtime.
    pub fn forget_soon(&self, chat_id: &str) {
        let index = self.clone();
        let chat_id = chat_id.to_owned();
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(move || index.forget(&chat_id));
            }
            Err(_) => index.forget(&chat_id),
        }
    }

    /// Drop the rows of every session not in `keep`.
    fn retain(&self, keep: &HashSet<String>) {
        let result = self.with_conn(|conn| {
            let stale: Vec<String> = {
                let mut ids = conn.prepare("SELECT chat_id FROM indexed")?;
                ids.query_map([], |row| row.get::<_, String>(0))?
                    .filter_map(Result::ok)
                    .filter(|id| !keep.contains(id))
                    .collect()
            };
            let tx = conn.transaction()?;
            for id in &stale {
                delete_rows(&tx, id)?;
                tx.execute("DELETE FROM indexed WHERE chat_id = ?1", params![id])?;
            }
            tx.commit()
        });
        if let Err(error) = result {
            tracing::warn!(%error, "message index: couldn't remove gone sessions");
        }
    }

    /// The stamp `chat_id` was last indexed at.
    pub fn stamp(&self, chat_id: &str) -> Result<Option<i64>, String> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT stamp FROM indexed WHERE chat_id = ?1",
                params![chat_id],
                |row| row.get(0),
            )
            .optional()
        })
    }

    /// The sessions matching every word of `query` (each as a word prefix),
    /// best first: each session's best message by BM25, ties to the newer.
    /// `visible` says which sessions may be returned.
    pub fn search(
        &self,
        query: &str,
        limit: Option<u16>,
        visible: impl Fn(&str) -> bool,
    ) -> Result<Vec<MessageSearchHit>, String> {
        let Some(expression) = match_expression(query) else {
            return Ok(Vec::new());
        };
        let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
        let rows = self.with_conn(|conn| {
            let mut select = conn.prepare(
                "SELECT chat_id, entry_id, role, created_at,
                        snippet(messages, 0, char(2), char(3), '…', 12)
                 FROM messages WHERE messages MATCH ?1
                 ORDER BY bm25(messages), created_at DESC LIMIT ?2",
            )?;
            let rows = select
                .query_map(params![expression, MAX_ROWS], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })?;
        let mut hits: Vec<MessageSearchHit> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        for (chat_id, entry_id, role, created_at, snippet) in rows {
            if let Some(&ix) = at.get(&chat_id) {
                hits[ix].matches += 1;
                continue;
            }
            if !visible(&chat_id) {
                continue;
            }
            let (snippet, ranges) = parse_snippet(&snippet);
            at.insert(chat_id.clone(), hits.len());
            hits.push(MessageSearchHit {
                chat_id,
                entry_id,
                author: if role == "user" {
                    MessageAuthor::User
                } else {
                    MessageAuthor::Assistant
                },
                created_at,
                snippet,
                ranges,
                matches: 1,
            });
        }
        hits.truncate(limit);
        Ok(hits)
    }

    fn with_conn<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
    ) -> Result<T, String> {
        let _busy = lock(&self.inner.busy);
        let mut conn = open(&self.inner.path).map_err(|e| e.to_string())?;
        f(&mut conn).map_err(|e| e.to_string())
    }
}

/// Open the index, making or remaking it as needed. A file that isn't a
/// database, or one of another schema, is a cache to throw away.
fn open(path: &Path) -> rusqlite::Result<Connection> {
    match open_once(path) {
        Ok(conn) => Ok(conn),
        Err(error) => {
            tracing::warn!(%error, "message index: rebuilding the index file");
            for suffix in ["", "-wal", "-shm"] {
                let mut file = path.as_os_str().to_owned();
                file.push(suffix);
                let _ = std::fs::remove_file(file);
            }
            open_once(path)
        }
    }
}

fn open_once(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    // Message text: owner-only (LO-4).
    halterio_rpc::private_fs::restrict_sqlite_files(path);
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version != SCHEMA_VERSION {
        conn.execute_batch(
            "DROP TABLE IF EXISTS messages;
             DROP TABLE IF EXISTS indexed;
             DROP TABLE IF EXISTS chat_rows;
             CREATE VIRTUAL TABLE messages USING fts5(
                 text, chat_id UNINDEXED, entry_id UNINDEXED, role UNINDEXED,
                 created_at UNINDEXED,
                 tokenize = 'unicode61 remove_diacritics 2'
             );
             CREATE TABLE indexed (chat_id TEXT PRIMARY KEY, stamp INTEGER NOT NULL) STRICT;
             CREATE TABLE chat_rows (
                 row INTEGER PRIMARY KEY, chat_id TEXT NOT NULL, entry_id TEXT NOT NULL,
                 hash INTEGER NOT NULL
             ) STRICT;
             CREATE INDEX chat_rows_chat ON chat_rows (chat_id);",
        )?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    Ok(conn)
}

/// Delete `chat_id`'s messages by their rowids: a filter on an UNINDEXED
/// column would scan every message in the index.
fn delete_rows(tx: &rusqlite::Transaction<'_>, chat_id: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM messages WHERE rowid IN (SELECT row FROM chat_rows WHERE chat_id = ?1)",
        params![chat_id],
    )?;
    tx.execute("DELETE FROM chat_rows WHERE chat_id = ?1", params![chat_id])?;
    Ok(())
}

/// What says a message's indexed row is still current. A different hasher in
/// a later build only means one full reindex.
fn fingerprint(role: &str, text: &str, created_at: i64) -> i64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (role, text, created_at).hash(&mut hasher);
    hasher.finish() as i64
}

/// The sessions running a turn.
fn working_chats(sessions: &[Session]) -> HashSet<String> {
    sessions
        .iter()
        .filter(|session| session.status == SessionStatus::Working)
        .map(|session| session.chat_id.clone())
        .collect()
}

/// When each session's latest turn ended, by the marks a session row keeps
/// across coalesced updates (`Session::last_turn_outcome`,
/// `last_completed_turn`). A new mark means a turn ended, even one whose
/// start was never seen. Sessions without a finished turn are left out.
fn turn_ends(sessions: &[Session]) -> HashMap<String, TurnEnd> {
    sessions
        .iter()
        .filter_map(|session| {
            let end = (
                session.last_turn_outcome.map(|outcome| outcome.finished_at),
                session.last_completed_turn.clone(),
            );
            (end != (None, None)).then(|| (session.chat_id.clone(), end))
        })
        .collect()
}

type TurnEnd = (Option<chrono::DateTime<chrono::Utc>>, Option<String>);

async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// A message's role and searchable text: its text parts, joined. `None` for
/// system rows and messages without text.
pub fn searchable(entry: &SessionMessageEntry) -> Option<(&'static str, String)> {
    let role = match entry.role {
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
        MessageRole::System => return None,
    };
    let mut text = String::new();
    for part in &entry.parts {
        if let MessagePart::Text { text: part, .. } = part {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(part);
            if text.len() >= MAX_MESSAGE_BYTES {
                break;
            }
        }
    }
    if text.len() > MAX_MESSAGE_BYTES {
        let mut cut = MAX_MESSAGE_BYTES;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
    }
    // The snippet markers can't be told apart from the text otherwise.
    if text.contains([OPEN, CLOSE]) {
        text = text.replace([OPEN, CLOSE], " ");
    }
    (!text.is_empty()).then_some((role, text))
}

/// An FTS5 query for `query`: every word, as a word prefix. `None` when no
/// word has a letter or digit in it.
pub fn match_expression(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split_whitespace()
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .map(|word| format!("\"{}\"*", word.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// Strip the snippet markers and fold whitespace runs to one space, keeping
/// the marked spans as byte ranges of the result.
pub fn parse_snippet(marked: &str) -> (String, Vec<(u32, u32)>) {
    let mut out = String::with_capacity(marked.len());
    let mut ranges = Vec::new();
    let mut start = None;
    let mut space = false;
    for ch in marked.trim().chars() {
        match ch {
            OPEN => start = Some(out.len()),
            CLOSE => {
                if let Some(start) = start.take()
                    && out.len() > start
                {
                    ranges.push((start as u32, out.len() as u32));
                }
            }
            ch if ch.is_whitespace() => space = true,
            ch => {
                if space && !out.is_empty() {
                    // A space before an opening marker belongs outside it.
                    match start {
                        Some(at) if at == out.len() => {
                            out.push(' ');
                            start = Some(out.len());
                        }
                        _ => out.push(' '),
                    }
                }
                space = false;
                out.push(ch);
            }
        }
    }
    (out, ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_turn_leaves_a_new_end_mark_even_unseen_while_working() {
        let session = |status: &str, finished: Option<&str>| -> Session {
            let mut row = serde_json::json!({
                "chatId": "c",
                "deviceId": "d",
                "status": status,
                "updatedAt": "2026-11-27T10:00:00Z",
            });
            if let Some(at) = finished {
                row["lastTurnOutcome"] =
                    serde_json::json!({"status": "completed", "finishedAt": at});
            }
            serde_json::from_value(row).unwrap()
        };
        assert!(
            turn_ends(&[session("idle", None)]).is_empty(),
            "no turn yet"
        );
        let first = turn_ends(&[session("idle", Some("2026-11-27T10:00:01Z"))]);
        // The next turn started and ended between two looks: idle both
        // times, but the mark moved.
        let second = turn_ends(&[session("idle", Some("2026-11-27T10:00:09Z"))]);
        assert!(first.contains_key("c"));
        assert_ne!(first.get("c"), second.get("c"));
        assert!(working_chats(&[session("working", None)]).contains("c"));
    }

    fn entry(id: &str, role: MessageRole, parts: Vec<MessagePart>) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role,
            parts,
            created_at: 1,
            device_id: "d".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn text(t: &str) -> MessagePart {
        MessagePart::Text {
            id: "p".into(),
            text: t.into(),
        }
    }

    #[test]
    fn only_user_and_assistant_text_is_searchable() {
        let reasoning = MessagePart::Reasoning {
            id: "r".into(),
            text: "secret thinking".into(),
        };
        let assistant = entry(
            "a",
            MessageRole::Assistant,
            vec![text("Hello"), reasoning, text("  world ")],
        );
        assert_eq!(
            searchable(&assistant),
            Some(("assistant", "Hello\nworld".into()))
        );
        assert_eq!(
            searchable(&entry("s", MessageRole::System, vec![text("x")])),
            None
        );
        assert_eq!(
            searchable(&entry("u", MessageRole::User, vec![text("  ")])),
            None
        );
    }

    #[test]
    fn long_messages_are_cut_on_a_char_boundary() {
        let long = "é".repeat(MAX_MESSAGE_BYTES);
        let (_, kept) = searchable(&entry("u", MessageRole::User, vec![text(&long)])).unwrap();
        assert!(kept.len() <= MAX_MESSAGE_BYTES);
        assert!(kept.len() > MAX_MESSAGE_BYTES - 4);
    }

    #[test]
    fn queries_become_quoted_prefixes() {
        assert_eq!(
            match_expression("deplo stag").as_deref(),
            Some("\"deplo\"* \"stag\"*")
        );
        assert_eq!(
            match_expression("say \"hi\"").as_deref(),
            Some("\"say\"* \"\"\"hi\"\"\"*")
        );
        assert_eq!(match_expression(" -- * "), None);
    }

    fn index() -> (tempfile::TempDir, MessageIndex) {
        let dir = tempfile::tempdir().unwrap();
        let docs = Arc::new(DocsStore::open(dir.path()).unwrap());
        let index = MessageIndex::new(dir.path(), docs);
        (dir, index)
    }

    fn at(id: &str, role: MessageRole, body: &str, created_at: i64) -> SessionMessageEntry {
        SessionMessageEntry {
            created_at,
            ..entry(id, role, vec![text(body)])
        }
    }

    #[test]
    fn each_session_once_best_match_first() {
        let (_dir, index) = index();
        index
            .replace(
                "long",
                1,
                &[
                    at("l1", MessageRole::User, "Let's look at the release notes, the build, the docs and the rollout of the release", 10),
                    at("l2", MessageRole::Assistant, "The release is out", 20),
                ],
            )
            .unwrap();
        index
            .replace(
                "short",
                1,
                &[at("s1", MessageRole::Assistant, "Release release", 5)],
            )
            .unwrap();
        index
            .replace("other", 1, &[at("o1", MessageRole::User, "Nothing here", 5)])
            .unwrap();
        let hits = index.search("release", None, |_| true).unwrap();
        let order: Vec<(&str, u32)> = hits
            .iter()
            .map(|hit| (hit.chat_id.as_str(), hit.matches))
            .collect();
        assert_eq!(order, [("short", 1), ("long", 2)]);
        assert_eq!(hits[1].entry_id, "l2", "a session's best message speaks for it");
        // Only sessions the caller may show.
        let hits = index.search("release", None, |id| id != "short").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].chat_id, "long");
        assert_eq!(index.search("release", Some(1), |_| true).unwrap().len(), 1);
    }

    #[test]
    fn every_word_must_match_and_accents_fold() {
        let (_dir, index) = index();
        index
            .replace("a", 1, &[at("1", MessageRole::User, "Ordered a café crème", 1)])
            .unwrap();
        assert_eq!(index.search("cafe creme", None, |_| true).unwrap().len(), 1);
        assert_eq!(index.search("CAF", None, |_| true).unwrap().len(), 1);
        assert!(index.search("cafe tea", None, |_| true).unwrap().is_empty());
    }

    #[test]
    fn replacing_and_forgetting_a_session() {
        let (dir, index) = index();
        index
            .replace("z", 1, &[at("9", MessageRole::User, "another first draft", 1)])
            .unwrap();
        index
            .replace("a", 7, &[at("1", MessageRole::User, "first draft", 1)])
            .unwrap();
        index
            .replace("a", 8, &[at("2", MessageRole::User, "second take", 1)])
            .unwrap();
        let drafts = |index: &MessageIndex| -> Vec<String> {
            let hits = index.search("draft", None, |_| true).unwrap();
            hits.into_iter().map(|hit| hit.chat_id).collect()
        };
        assert_eq!(drafts(&index), ["z"], "only a's own rows were replaced");
        assert_eq!(index.search("second", None, |_| true).unwrap().len(), 1);
        assert_eq!(index.stamp("a").unwrap(), Some(8));
        index.forget("a");
        assert!(index.search("second", None, |_| true).unwrap().is_empty());
        assert_eq!(index.stamp("a").unwrap(), None);
        assert_eq!(drafts(&index), ["z"], "forgetting a leaves z");

        // A damaged file is rebuilt, empty, rather than failing every search.
        index
            .replace("b", 1, &[at("1", MessageRole::User, "kept", 1)])
            .unwrap();
        std::fs::write(dir.path().join(FILE), b"not a database at all").unwrap();
        assert!(index.search("kept", None, |_| true).unwrap().is_empty());
        assert_eq!(index.stamp("b").unwrap(), None);
    }

    #[test]
    fn a_turn_end_writes_only_what_changed() {
        let (_dir, index) = index();
        let rows = |index: &MessageIndex| -> Vec<(String, i64)> {
            index
                .with_conn(|conn| {
                    let mut select =
                        conn.prepare("SELECT entry_id, row FROM chat_rows ORDER BY row")?;
                    select
                        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect()
                })
                .unwrap()
        };
        let first = at("1", MessageRole::User, "plan the migration", 1);
        let reply = at("2", MessageRole::Assistant, "Here is a plan", 2);
        index.replace("a", 1, &[first.clone(), reply.clone()]).unwrap();
        let before = rows(&index);
        // The reply grew and a new prompt came: the first message stays put.
        let longer = at("2", MessageRole::Assistant, "Here is a plan in three steps", 2);
        let next = at("3", MessageRole::User, "do step one", 3);
        index
            .replace("a", 2, &[first, longer, next])
            .unwrap();
        let after = rows(&index);
        assert_eq!(after[0], before[0], "unchanged message keeps its row");
        assert_eq!(after.len(), 3);
        assert_ne!(after[1].1, before[1].1, "the grown reply was rewritten");
        assert_eq!(index.search("three steps", None, |_| true).unwrap().len(), 1);
        // An edit that cut the transcript drops the rows after the cut.
        index
            .replace("a", 3, &[at("1", MessageRole::User, "plan the migration", 1)])
            .unwrap();
        assert_eq!(rows(&index).len(), 1);
        assert!(index.search("three", None, |_| true).unwrap().is_empty());
    }

    #[test]
    fn snapshots_are_indexed_once_per_save() {
        let dir = tempfile::tempdir().unwrap();
        let docs = Arc::new(DocsStore::open(dir.path()).unwrap());
        let index = MessageIndex::new(dir.path(), docs.clone());
        assert_eq!(index.index_snapshot("c"), Ok(false), "no snapshot yet");
        let doc = SessionDoc::init("c").unwrap();
        doc.push_message(&at("1", MessageRole::User, "remember the codeword pineapple", 1))
            .unwrap();
        docs.save_snapshot("c", &doc.export_snapshot().unwrap())
            .unwrap();
        assert_eq!(index.index_snapshot("c"), Ok(true));
        assert_eq!(index.index_snapshot("c"), Ok(false), "unchanged");
        assert_eq!(index.search("pineapple", None, |_| true).unwrap().len(), 1);
    }

    /// A save adds to the chat's log and leaves its snapshot row alone.
    #[test]
    fn a_save_to_the_log_is_indexed_too() {
        use halterio_sync::{ChatLog, Fold};
        let dir = tempfile::tempdir().unwrap();
        let docs = Arc::new(DocsStore::open(dir.path()).unwrap());
        let index = MessageIndex::new(dir.path(), docs.clone());
        let doc = SessionDoc::init("c").unwrap();
        let mut log = ChatLog::new(docs.clone(), "c", None);
        for (id, word) in [("1", "pineapple"), ("2", "marzipan"), ("3", "rhubarb")] {
            doc.push_message(&at(id, MessageRole::User, word, 1))
                .unwrap();
            log.save(doc.doc(), None, Fold::Full).unwrap();
            assert_eq!(index.index_snapshot("c"), Ok(true), "{word}");
            assert_eq!(index.index_snapshot("c"), Ok(false), "unchanged");
            assert_eq!(index.search(word, None, |_| true).unwrap().len(), 1);
        }
        assert!(log.has_log());
        log.save(doc.doc(), None, Fold::Close).unwrap();
        assert_eq!(index.index_snapshot("c"), Ok(false), "folding adds no text");
    }

    #[test]
    fn snippets_lose_markers_and_line_breaks() {
        let (text, ranges) = parse_snippet("…we \u{2}deploy\u{3}ed\n\nto \u{2}staging\u{3} …");
        assert_eq!(text, "…we deployed to staging …");
        let marked: Vec<&str> = ranges
            .iter()
            .map(|(a, b)| &text[*a as usize..*b as usize])
            .collect();
        assert_eq!(marked, ["deploy", "staging"]);
    }
}
