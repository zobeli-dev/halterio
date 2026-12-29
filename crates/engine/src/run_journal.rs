//! Per-session on-disk event journal (port of halterio's `run-journal.ts`, JSONL-shaped).
//!
//! One append-only JSONL file per chat under `{data_dir}/journals/{chat_id}.jsonl`; each
//! line is `{"seq": n, "event": AgentEvent}` with a monotonically increasing `seq`. The
//! journal is the durable replay source for live streams (`Subscribe` = replay then tail
//! the broadcast hub) and the crash-recovery gauge: a journal whose LAST event is not
//! `Done` belongs to a run that died mid-stream — boot recovery stamps its doc entry
//! `aborted` and closes the journal with a synthetic `Done`. A turn the engine's own
//! shutdown cut off closes normally, so a `{chat_id}.shutdown` marker beside the
//! journal flags it for the same pick-up on the next boot.
//!
//! Stream deltas are written in batches (one write per commit window, [`RunJournal::flush`])
//! rather than one write per event. What boot recovery reads stays on disk at once: every
//! event other than a delta, the first delta of each stretch between them, and the first
//! subagent event, so a crash loses only deltas that change neither whether the journal
//! ends with `Done` nor what the turn's tail says (`sessions::turn_tail`). Every read
//! writes the chat's batch first, so a replay misses nothing a live stream sent.
//!
//! Finished turns don't stay: a background pass cuts each journal down to its last turn
//! ([`trim`]). A torn trailing line from a crash mid-write is tolerated everywhere.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use halterio_proto::AgentEvent;

pub mod trim;

#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JournalLine {
    seq: u64,
    event: AgentEvent,
}

/// [`JournalLine`] by reference: an append serializes without cloning the event.
#[derive(Serialize)]
struct JournalLineRef<'a> {
    seq: u64,
    event: &'a AgentEvent,
}

/// The most a batch holds before it is written regardless.
const BATCH_MAX_BYTES: usize = 64 * 1024;
/// The oldest a batch gets before the next append writes it.
const BATCH_MAX_AGE: std::time::Duration = std::time::Duration::from_millis(120);

struct ChatJournal {
    file: File,
    next_seq: u64,
    /// True when the file ends without a newline (torn write) — the next append
    /// starts with one so the torn line stays isolated.
    needs_newline: bool,
    /// Whole lines appended but not written yet, and since when.
    batch: Vec<u8>,
    batch_since: Option<std::time::Instant>,
    /// A non-empty parent delta was written since the last event written at
    /// once: further deltas may wait in the batch.
    wrote_delta: bool,
    /// Likewise a subagent event.
    wrote_subagent: bool,
    /// The last command list written, hashed. Some agents send the same one
    /// (20 KB) every few seconds: 75% of a 2.8 MB journal.
    commands: Option<u64>,
}

impl ChatJournal {
    /// Whether `event` may wait in the batch: a delta, or a subagent event,
    /// once one like it is on disk since the last event written at once.
    /// Everything recovery reads is then on disk without waiting.
    fn batches(&self, event: &AgentEvent) -> bool {
        match event {
            AgentEvent::TextDelta { .. } | AgentEvent::ReasoningDelta { .. } => self.wrote_delta,
            AgentEvent::Subagent { .. } => self.wrote_subagent,
            _ => false,
        }
    }

    /// Note an event written at once (with the batch before it).
    fn wrote(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::TextDelta { text } | AgentEvent::ReasoningDelta { text } => {
                self.wrote_delta |= !text.trim().is_empty();
            }
            AgentEvent::Subagent { .. } => self.wrote_subagent = true,
            _ => {
                self.wrote_delta = false;
                self.wrote_subagent = false;
            }
        }
    }

    fn write_batch(&mut self) -> std::io::Result<()> {
        self.batch_since = None;
        if self.batch.is_empty() {
            return Ok(());
        }
        let result = self.file.write_all(&self.batch);
        self.batch.clear();
        result
    }
}

impl Drop for ChatJournal {
    fn drop(&mut self) {
        if let Err(err) = self.write_batch() {
            tracing::warn!(error = %err, "journal batch write failed");
        }
    }
}

/// Append-only JSONL journal store, one file per chat.
pub struct RunJournal {
    dir: PathBuf,
    open_files: Mutex<HashMap<String, ChatJournal>>,
}

impl Drop for RunJournal {
    fn drop(&mut self) {
        self.flush_all();
    }
}

impl RunJournal {
    pub fn open(dir: impl AsRef<Path>) -> Result<Self, JournalError> {
        let dir = dir.as_ref().to_path_buf();
        halterio_rpc::private_fs::create_private_dir_all(&dir)?;
        halterio_rpc::private_fs::restrict_dir(&dir);
        Ok(Self {
            dir,
            open_files: Mutex::new(HashMap::new()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, ChatJournal>> {
        self.open_files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Write `chat_id`'s batched deltas now (the run loop's commit window,
    /// and every read).
    pub fn flush(&self, chat_id: &str) {
        if let Some(journal) = self.lock().get_mut(chat_id)
            && let Err(err) = journal.write_batch()
        {
            tracing::warn!(chat = %chat_id, error = %err, "journal batch write failed");
        }
    }

    fn flush_all(&self) {
        for (chat_id, journal) in self.lock().iter_mut() {
            if let Err(err) = journal.write_batch() {
                tracing::warn!(chat = %chat_id, error = %err, "journal batch write failed");
            }
        }
    }

    fn path_for(&self, chat_id: &str) -> PathBuf {
        self.dir.join(format!("{}.jsonl", sanitize_id(chat_id)))
    }

    fn attempts_path(&self, chat_id: &str) -> PathBuf {
        self.dir.join(format!("{}.resume", sanitize_id(chat_id)))
    }

    fn shutdown_path(&self, chat_id: &str) -> PathBuf {
        self.dir.join(format!("{}.shutdown", sanitize_id(chat_id)))
    }

    fn stop_path(&self, chat_id: &str) -> PathBuf {
        self.dir.join(format!("{}.stopped", sanitize_id(chat_id)))
    }

    /// Auto-resume revival budget (halterio `resumeAttempt`/`MAX_AUTO_RESUME`):
    /// persisted beside the journal so a run that CRASHES THE ENGINE cannot
    /// revive itself in an infinite boot loop. Stored as `{count} {last_ms}`;
    /// a ledger whose last revival is older than `since_ms` has expired (a
    /// chain from days ago must not refuse today's crash). A bare count (the
    /// older format) never expires.
    pub fn resume_attempts(&self, chat_id: &str, since_ms: i64) -> u32 {
        let Ok(raw) = std::fs::read_to_string(self.attempts_path(chat_id)) else {
            return 0;
        };
        let mut fields = raw.split_whitespace();
        let count = fields.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        match fields.next().and_then(|s| s.parse::<i64>().ok()) {
            Some(last) if last < since_ms => 0,
            _ => count,
        }
    }

    /// Record one revival at `at_ms`, counting on from the unexpired ledger
    /// (`since_ms` as in [`Self::resume_attempts`]); returns the new count.
    pub fn note_resume_attempt(&self, chat_id: &str, at_ms: i64, since_ms: i64) -> u32 {
        let next = self.resume_attempts(chat_id, since_ms) + 1;
        if let Err(err) = std::fs::write(self.attempts_path(chat_id), format!("{next} {at_ms}")) {
            tracing::warn!(chat = %chat_id, error = %err, "resume-attempt ledger write failed");
        }
        next
    }

    /// Mark a chat whose turn the engine's own shutdown cut off (at `at_ms`):
    /// its journal closes with an ordinary `Done{interrupted}`, so this marker
    /// is what tells the next boot the turn was not the user's to end.
    pub fn note_shutdown_interrupt(&self, chat_id: &str, at_ms: i64) {
        if let Err(err) = std::fs::write(self.shutdown_path(chat_id), at_ms.to_string()) {
            tracing::warn!(chat = %chat_id, error = %err, "shutdown marker write failed");
        }
    }

    /// Chats marked by [`Self::note_shutdown_interrupt`], with when.
    pub fn shutdown_interrupts(&self) -> Result<Vec<(String, i64)>, JournalError> {
        let mut marked = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("shutdown") {
                continue;
            }
            let Some(chat_id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let at = std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            marked.push((chat_id.to_string(), at));
        }
        marked.sort();
        Ok(marked)
    }

    pub fn clear_shutdown_interrupt(&self, chat_id: &str) {
        let _ = std::fs::remove_file(self.shutdown_path(chat_id));
    }

    /// Mark a chat whose turn the user stopped. Its journal closes only once
    /// the stopped run settles (seconds later, for a harness slow to let
    /// go): an engine that dies in between leaves a journal that reads as a
    /// crash, and this marker keeps the next boot from reviving the turn.
    pub fn note_user_stop(&self, chat_id: &str) {
        if let Err(err) = std::fs::write(self.stop_path(chat_id), b"") {
            tracing::warn!(chat = %chat_id, error = %err, "stop marker write failed");
        }
    }

    /// Whether [`Self::note_user_stop`] marked the chat's last turn.
    pub fn user_stopped(&self, chat_id: &str) -> bool {
        self.stop_path(chat_id).exists()
    }

    pub fn clear_user_stop(&self, chat_id: &str) {
        let _ = std::fs::remove_file(self.stop_path(chat_id));
    }

    /// A cleanly completed turn resets the budget — only consecutive
    /// crash-revive-crash cycles exhaust it.
    pub fn clear_resume_attempts(&self, chat_id: &str) {
        let _ = std::fs::remove_file(self.attempts_path(chat_id));
    }

    /// Append one event; returns its journal seq. A command list equal to the
    /// last one written isn't written again (the last seq comes back).
    pub fn append(&self, chat_id: &str, event: &AgentEvent) -> Result<u64, JournalError> {
        let mut files = self.lock();
        if !files.contains_key(chat_id) {
            // Bound the open-fd set: entries were never removed, so every chat
            // ever run held a descriptor for the process lifetime. Dropping is
            // safe — the next append reopens and rescans the tail. The cap
            // comfortably exceeds concurrent runs, so eviction stays rare.
            const OPEN_FILE_CAP: usize = 16;
            if files.len() >= OPEN_FILE_CAP {
                // Each writes its batch as it drops.
                files.clear();
            }
            let path = self.path_for(chat_id);
            let (next_seq, needs_newline) = scan_tail(&path)?;
            // Run output: owner-only on Unix (LO-4).
            let file = halterio_rpc::private_fs::private_open_options()
                .create(true)
                .append(true)
                .open(&path)?;
            files.insert(
                chat_id.to_string(),
                ChatJournal {
                    file,
                    next_seq,
                    needs_newline,
                    batch: Vec::new(),
                    batch_since: None,
                    wrote_delta: false,
                    wrote_subagent: false,
                    commands: None,
                },
            );
        }
        // Entry guaranteed present; avoid unwrap in a library path regardless.
        let Some(journal) = files.get_mut(chat_id) else {
            return Err(JournalError::Io(std::io::Error::other(
                "journal entry vanished under lock",
            )));
        };
        if let AgentEvent::AvailableCommands { commands } = event {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut hasher = DefaultHasher::new();
            serde_json::to_vec(commands)?.hash(&mut hasher);
            let hash = hasher.finish();
            if journal.commands.replace(hash) == Some(hash) {
                return Ok(journal.next_seq - 1);
            }
        }
        let seq = journal.next_seq;
        let line = serde_json::to_vec(&JournalLineRef { seq, event })?;
        if journal.needs_newline {
            journal.batch.push(b'\n');
            journal.needs_newline = false;
        }
        journal.batch.extend_from_slice(&line);
        journal.batch.push(b'\n');
        journal.next_seq = seq + 1;
        let since = *journal
            .batch_since
            .get_or_insert_with(std::time::Instant::now);
        let waits = journal.batches(event)
            && journal.batch.len() < BATCH_MAX_BYTES
            && since.elapsed() < BATCH_MAX_AGE;
        if !waits {
            journal.write_batch()?;
            journal.wrote(event);
        }
        Ok(seq)
    }

    /// Events with `seq > after_seq`, in order. A cursor ahead of the last issued seq is
    /// from a previous era (file replaced) — falls back to a full replay, mirroring halterio.
    pub fn replay(
        &self,
        chat_id: &str,
        after_seq: u64,
    ) -> Result<Vec<(u64, AgentEvent)>, JournalError> {
        self.flush(chat_id);
        let path = self.path_for(chat_id);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let all = read_lines(&path)?;
        let last_seq = all.last().map(|(seq, _)| *seq).unwrap_or(0);
        let from = if after_seq > last_seq { 0 } else { after_seq };
        Ok(all.into_iter().filter(|(seq, _)| *seq > from).collect())
    }

    /// The last event in a chat's journal, if any (ignores a torn tail line).
    pub fn last_event(&self, chat_id: &str) -> Result<Option<(u64, AgentEvent)>, JournalError> {
        self.flush(chat_id);
        last_valid_line(&self.path_for(chat_id))
    }

    /// Valid events newest-first, read backwards from the end of the file — for
    /// callers that want the most recent match and can stop early instead of
    /// materialising the whole journal like `replay` does.
    pub fn events_rev(
        &self,
        chat_id: &str,
    ) -> Result<impl Iterator<Item = Result<(u64, AgentEvent), JournalError>>, JournalError> {
        self.flush(chat_id);
        RevEvents::open(&self.path_for(chat_id))
    }

    /// Crash-recovery scan: chat ids whose journal's last event is NOT a `Done` — their
    /// runs died mid-stream and need recovery (stamp `aborted`, close the journal).
    pub fn stale_sessions(&self) -> Result<Vec<String>, JournalError> {
        self.flush_all();
        let mut stale = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(chat_id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            // Tail read only: journals reach tens of MB and boot scans every one.
            match last_valid_line(&path)? {
                Some((_, AgentEvent::Done { .. })) | None => {}
                Some(_) => stale.push(chat_id.to_string()),
            }
        }
        stale.sort();
        Ok(stale)
    }

    /// Where the journals are (`{store_root}/journals`).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Settings → Storage (IM25): remove a chat's journal and the markers
    /// beside it (resume budget, shutdown, stop), for a chat that no longer
    /// exists. Returns the bytes removed.
    pub fn forget(&self, chat_id: &str) -> u64 {
        if let Some(mut journal) = self.lock().remove(chat_id) {
            journal.batch.clear(); // its file goes too
        }
        let mut freed = 0;
        for path in [
            self.path_for(chat_id),
            self.attempts_path(chat_id),
            self.shutdown_path(chat_id),
            self.stop_path(chat_id),
        ] {
            let bytes = std::fs::symlink_metadata(&path)
                .map(|m| m.len())
                .unwrap_or(0);
            if std::fs::remove_file(&path).is_ok() {
                freed += bytes;
            }
        }
        freed
    }

    /// Remove a chat's journal file entirely (tests).
    pub fn discard(&self, chat_id: &str) -> Result<(), JournalError> {
        if let Some(mut journal) = self.lock().remove(chat_id) {
            journal.batch.clear(); // its file goes too
        }
        let path = self.path_for(chat_id);
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }
}

/// Parse every valid line; malformed lines (torn tail writes) are skipped.
fn read_lines(path: &Path) -> Result<Vec<(u64, AgentEvent)>, JournalError> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for line in BufReader::new(file).lines() {
        if let Some(parsed) = parse_line(path, &line?) {
            out.push(parsed);
        }
    }
    Ok(out)
}

/// One journal line → `(seq, event)`; blank lines are skipped silently, malformed
/// ones (torn tail writes) with a warning.
fn parse_line(path: &Path, line: &str) -> Option<(u64, AgentEvent)> {
    if line.trim().is_empty() {
        return None;
    }
    match serde_json::from_str::<JournalLine>(line) {
        Ok(parsed) => Some((parsed.seq, parsed.event)),
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "journal: skipping malformed line");
            None
        }
    }
}

/// The last valid event in the file — what `read_lines(path).last()` returns, without
/// reading more than the tail.
fn last_valid_line(path: &Path) -> Result<Option<(u64, AgentEvent)>, JournalError> {
    RevEvents::open(path)?.next().transpose()
}

/// Next seq (last valid seq + 1, starting at 1) and whether the file ends mid-line.
fn scan_tail(path: &Path) -> Result<(u64, bool), JournalError> {
    let Some(mut lines) = RevLines::open(path)? else {
        return Ok((1, false));
    };
    let needs_newline = lines.ends_mid_line()?;
    let next_seq = RevEvents::from_lines(path, Some(lines))
        .next()
        .transpose()?
        .map(|(seq, _)| seq + 1)
        .unwrap_or(1);
    Ok((next_seq, needs_newline))
}

/// First tail-read size. Journal lines are usually far shorter; a longer line grows the
/// read geometrically, so a multi-MB line costs O(len) rather than O(len²).
const TAIL_CHUNK: usize = 64 * 1024;

/// Raw lines of a file, last to first, read backwards in chunks — memory is bounded by
/// the longest line rather than the file. `\n` separators are stripped (a preceding `\r`
/// is left in place; JSON parsing treats it as whitespace), so a file ending in `\n`
/// yields an empty line first, which callers skip like any blank line.
struct RevLines {
    file: File,
    /// File offset of `buf[0]`; bytes before it have not been read yet.
    pos: u64,
    /// Read but not yet yielded: the file's bytes `[pos, pos + buf.len())`.
    buf: Vec<u8>,
    finished: bool,
}

impl RevLines {
    /// `None` when the file does not exist (an empty journal, as `read_lines` treats it).
    fn open(path: &Path) -> std::io::Result<Option<Self>> {
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let pos = file.metadata()?.len();
        Ok(Some(Self {
            file,
            pos,
            buf: Vec::new(),
            finished: false,
        }))
    }

    /// Prepend the previous chunk of the file to `buf` (at least as large as `buf`).
    fn fill(&mut self) -> std::io::Result<()> {
        let want = TAIL_CHUNK.max(self.buf.len()) as u64;
        let n = want.min(self.pos);
        self.pos -= n;
        let mut chunk = vec![0u8; n as usize];
        self.file.seek(SeekFrom::Start(self.pos))?;
        self.file.read_exact(&mut chunk)?;
        chunk.extend_from_slice(&self.buf);
        self.buf = chunk;
        Ok(())
    }

    /// True when the file is non-empty and its last byte is not `\n` (a torn write).
    /// Call before the first `next_line`.
    fn ends_mid_line(&mut self) -> std::io::Result<bool> {
        if self.buf.is_empty() && self.pos > 0 {
            self.fill()?;
        }
        Ok(self.buf.last().is_some_and(|b| *b != b'\n'))
    }

    fn next_line(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        Ok(self.next_line_at()?.map(|(_, line)| line))
    }

    /// [`Self::next_line`] with the line's offset in the file.
    fn next_line_at(&mut self) -> std::io::Result<Option<(u64, Vec<u8>)>> {
        loop {
            if self.finished {
                return Ok(None);
            }
            if let Some(i) = self.buf.iter().rposition(|b| *b == b'\n') {
                let line = self.buf.split_off(i + 1);
                self.buf.truncate(i);
                return Ok(Some((self.pos + i as u64 + 1, line)));
            }
            if self.pos == 0 {
                self.finished = true;
                return Ok(Some((0, std::mem::take(&mut self.buf))));
            }
            self.fill()?;
        }
    }
}

/// Valid journal events newest-first: `read_lines` in reverse, with the same
/// blank/malformed-line skipping, reading only as far back as the caller iterates.
struct RevEvents {
    path: PathBuf,
    /// `None` once exhausted, after an I/O error, or when the file does not exist.
    lines: Option<RevLines>,
}

impl RevEvents {
    fn open(path: &Path) -> Result<Self, JournalError> {
        Ok(Self::from_lines(path, RevLines::open(path)?))
    }

    fn from_lines(path: &Path, lines: Option<RevLines>) -> Self {
        Self {
            path: path.to_path_buf(),
            lines,
        }
    }
}

impl Iterator for RevEvents {
    type Item = Result<(u64, AgentEvent), JournalError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let raw = match self.lines.as_mut()?.next_line() {
                Ok(Some(raw)) => raw,
                Ok(None) => {
                    self.lines = None;
                    return None;
                }
                Err(err) => {
                    self.lines = None;
                    return Some(Err(err.into()));
                }
            };
            // A torn write can split a multi-byte char: treat it as malformed too.
            let Ok(line) = std::str::from_utf8(&raw) else {
                tracing::warn!(path = %self.path.display(), "journal: skipping non-UTF-8 line");
                continue;
            };
            if let Some(parsed) = parse_line(&self.path, line) {
                return Some(Ok(parsed));
            }
        }
    }
}

/// Journal (`.jsonl`) and resume-budget (`.resume`) paths for `chat_id` under an
/// arbitrary journals directory — profile import copies these files between
/// profiles without opening a `RunJournal`.
pub fn journal_paths(dir: &Path, chat_id: &str) -> (PathBuf, PathBuf) {
    let stem = sanitize_id(chat_id);
    (
        dir.join(format!("{stem}.jsonl")),
        dir.join(format!("{stem}.resume")),
    )
}

/// Chat ids become file names; anything outside a conservative set is replaced so a
/// hostile id cannot traverse paths. (Ids are uuids in practice.)
pub(crate) fn sanitize_id(chat_id: &str) -> String {
    chat_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::DoneStatus;

    fn text(s: &str) -> AgentEvent {
        AgentEvent::TextDelta { text: s.into() }
    }

    fn done() -> AgentEvent {
        AgentEvent::Done {
            status: DoneStatus::Completed,
            result: None,
            error: None,
            session_id: None,
        }
    }

    #[test]
    fn appends_are_monotonic_and_replayable() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        assert_eq!(journal.append("chat-1", &text("a")).unwrap(), 1);
        assert_eq!(journal.append("chat-1", &text("b")).unwrap(), 2);
        assert_eq!(journal.append("chat-1", &done()).unwrap(), 3);

        let all = journal.replay("chat-1", 0).unwrap();
        assert_eq!(all.len(), 3);
        let after = journal.replay("chat-1", 2).unwrap();
        assert_eq!(after.len(), 1);
        assert!(matches!(after[0].1, AgentEvent::Done { .. }));
        // Era fallback: cursor ahead of last seq replays everything.
        assert_eq!(journal.replay("chat-1", 99).unwrap().len(), 3);
    }

    fn delta(s: &str) -> AgentEvent {
        AgentEvent::ReasoningDelta { text: s.into() }
    }

    fn sub(event: AgentEvent) -> AgentEvent {
        AgentEvent::Subagent {
            parent_tool_use_id: "t1".into(),
            event: Box::new(event),
        }
    }

    fn on_disk(dir: &Path, chat: &str) -> Vec<(u64, AgentEvent)> {
        read_lines(&dir.join(format!("{chat}.jsonl"))).unwrap()
    }

    /// Deltas after the first of a stretch wait for the commit window; what
    /// recovery reads never does. A crash (the batch lost) leaves a tail
    /// that reads as the whole stream would.
    #[test]
    fn deltas_batch_but_what_recovery_reads_is_on_disk_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        let chat = "chat-1";
        let started = AgentEvent::SessionStarted {
            harness: halterio_proto::HarnessId::Mock,
            model: "m".into(),
            tools: vec![],
            cwd: "/tmp".into(),
            session_id: "s".into(),
            assistant_message_id: "a".into(),
        };
        journal.append(chat, &started).unwrap();
        // An empty heartbeat isn't output: the first real delta still goes at once.
        journal.append(chat, &text("")).unwrap();
        journal.append(chat, &text("first")).unwrap();
        assert_eq!(on_disk(dir.path(), chat).len(), 3);
        for word in ["b", "c", "d"] {
            journal.append(chat, &text(word)).unwrap();
        }
        journal.append(chat, &delta("e")).unwrap();
        journal.append(chat, &sub(text("x"))).unwrap();
        journal.append(chat, &sub(text("y"))).unwrap();
        // The first subagent event went at once (with the batch before it).
        assert_eq!(on_disk(dir.path(), chat).len(), 8);
        journal.append(chat, &text("f")).unwrap();
        assert_eq!(on_disk(dir.path(), chat).len(), 8, "waiting");
        // A crash now: what recovery reads of the turn is already there.
        let tail: Vec<_> = on_disk(dir.path(), chat)
            .into_iter()
            .map(|(_, e)| e)
            .collect();
        assert!(matches!(tail.last(), Some(AgentEvent::Subagent { .. })));
        // The commit window writes the rest.
        journal.flush(chat);
        assert_eq!(on_disk(dir.path(), chat).len(), 10);
        // Anything else goes at once, the batch before it, in order.
        journal.append(chat, &text("g")).unwrap();
        journal.append(chat, &done()).unwrap();
        let all = on_disk(dir.path(), chat);
        assert_eq!(all.len(), 12);
        assert!(
            all.windows(2).all(|w| w[1].0 == w[0].0 + 1),
            "seqs in order"
        );
        assert!(matches!(all.last(), Some((12, AgentEvent::Done { .. }))));
        // After a Done, the next turn's first delta goes at once: the
        // journal no longer ends with Done.
        journal.append(chat, &text("next")).unwrap();
        assert_eq!(journal.stale_sessions().unwrap(), vec![chat.to_string()]);
        assert_eq!(on_disk(dir.path(), chat).len(), 13);
    }

    /// A reader sees what was appended, batched or not.
    #[test]
    fn reads_write_the_batch_first() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        journal.append("chat-1", &text("a")).unwrap();
        journal.append("chat-1", &text("b")).unwrap();
        assert_eq!(on_disk(dir.path(), "chat-1").len(), 1);
        assert_eq!(journal.replay("chat-1", 0).unwrap().len(), 2);
        journal.append("chat-1", &text("c")).unwrap();
        assert!(matches!(
            journal.last_event("chat-1").unwrap(),
            Some((3, AgentEvent::TextDelta { .. }))
        ));
        journal.append("chat-1", &text("d")).unwrap();
        assert_eq!(journal.events_rev("chat-1").unwrap().count(), 4);
        // Dropped (an engine that exits): the batch is written.
        journal.append("chat-1", &text("e")).unwrap();
        drop(journal);
        assert_eq!(on_disk(dir.path(), "chat-1").len(), 5);
        // Evicted from the open set: written as well.
        let journal = RunJournal::open(dir.path()).unwrap();
        journal.append("chat-1", &text("f")).unwrap();
        journal.append("chat-1", &text("g")).unwrap();
        for n in 0..16 {
            journal.append(&format!("other-{n}"), &done()).unwrap();
        }
        assert_eq!(on_disk(dir.path(), "chat-1").len(), 7);
    }

    #[test]
    fn seq_continues_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        {
            let journal = RunJournal::open(dir.path()).unwrap();
            journal.append("chat-1", &text("a")).unwrap();
        }
        let journal = RunJournal::open(dir.path()).unwrap();
        assert_eq!(journal.append("chat-1", &text("b")).unwrap(), 2);
    }

    #[test]
    fn stale_scan_flags_journals_without_terminal_done() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        journal.append("dead", &text("partial")).unwrap();
        journal.append("clean", &text("full")).unwrap();
        journal.append("clean", &done()).unwrap();
        assert_eq!(journal.stale_sessions().unwrap(), vec!["dead".to_string()]);
        // Closing the stale journal with a Done clears the flag.
        journal.append("dead", &done()).unwrap();
        assert!(journal.stale_sessions().unwrap().is_empty());
    }

    #[test]
    fn resume_ledger_counts_on_and_expires() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        assert_eq!(journal.resume_attempts("chat-1", 0), 0);
        assert_eq!(journal.note_resume_attempt("chat-1", 1_000, 0), 1);
        assert_eq!(journal.note_resume_attempt("chat-1", 2_000, 0), 2);
        assert_eq!(journal.resume_attempts("chat-1", 2_000), 2);
        // The last revival is older than the window: the chain has expired.
        assert_eq!(journal.resume_attempts("chat-1", 2_001), 0);
        assert_eq!(journal.note_resume_attempt("chat-1", 9_000, 5_000), 1);
        journal.clear_resume_attempts("chat-1");
        assert_eq!(journal.resume_attempts("chat-1", 0), 0);
        // The older bare-count format still counts, and never expires.
        std::fs::write(dir.path().join("chat-2.resume"), "3").unwrap();
        assert_eq!(journal.resume_attempts("chat-2", i64::MAX), 3);
    }

    #[test]
    fn shutdown_markers_list_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        journal.append("chat-b", &done()).unwrap();
        journal.note_shutdown_interrupt("chat-b", 42);
        journal.note_shutdown_interrupt("chat-a", 7);
        assert_eq!(
            journal.shutdown_interrupts().unwrap(),
            vec![("chat-a".to_string(), 7), ("chat-b".to_string(), 42)]
        );
        // A marker never makes a closed journal stale.
        assert!(journal.stale_sessions().unwrap().is_empty());
        journal.clear_shutdown_interrupt("chat-a");
        assert_eq!(
            journal.shutdown_interrupts().unwrap(),
            vec![("chat-b".to_string(), 42)]
        );
    }

    #[test]
    fn torn_tail_line_is_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        {
            let journal = RunJournal::open(dir.path()).unwrap();
            journal.append("chat-1", &text("a")).unwrap();
        }
        // Simulate a crash mid-write: garbage with no trailing newline.
        let path = dir.path().join("chat-1.jsonl");
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"{\"seq\":2,\"event\":{\"type\":\"textD")
            .unwrap();
        drop(f);

        let journal = RunJournal::open(dir.path()).unwrap();
        assert_eq!(journal.replay("chat-1", 0).unwrap().len(), 1);
        assert_eq!(journal.append("chat-1", &text("b")).unwrap(), 2);
        let all = journal.replay("chat-1", 0).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].0, 2);
    }

    fn line(seq: u64, event: AgentEvent) -> String {
        serde_json::to_string(&JournalLine { seq, event }).unwrap()
    }

    fn rev_lines(path: &Path) -> Vec<Vec<u8>> {
        let Some(mut lines) = RevLines::open(path).unwrap() else {
            return Vec::new();
        };
        std::iter::from_fn(|| lines.next_line().unwrap()).collect()
    }

    /// Journal contents covering the tail reader's edge cases; each must read the same
    /// backwards as the full forward parse did.
    fn tail_cases() -> Vec<(&'static str, Vec<u8>)> {
        let huge = "x".repeat(5 * TAIL_CHUNK + 123);
        let a = line(1, text("a"));
        let b = line(2, text("b"));
        let big = line(3, text(&huge));
        let fin = line(4, done());
        vec![
            ("empty", Vec::new()),
            ("only-newlines", b"\n\n\r\n  \n".to_vec()),
            ("trailing-newline", format!("{a}\n{b}\n").into_bytes()),
            ("no-trailing-newline", format!("{a}\n{b}").into_bytes()),
            ("crlf", format!("{a}\r\n{b}\r\n").into_bytes()),
            (
                "blank-lines-at-end",
                format!("{a}\n{b}\n\n  \n").into_bytes(),
            ),
            (
                "garbage-last-line",
                format!("{a}\n{b}\n{{\"seq\":3,\"event\":{{\"type\":\"textD").into_bytes(),
            ),
            (
                "garbage-then-newline",
                format!("{a}\n{b}\nnot json\n\n").into_bytes(),
            ),
            ("all-garbage", b"nope\n{\"seq\":\nstill nope".to_vec()),
            (
                "multi-chunk-last-line",
                format!("{a}\n{big}\n").into_bytes(),
            ),
            (
                "multi-chunk-last-line-unterminated",
                format!("{a}\n{big}").into_bytes(),
            ),
            (
                "multi-chunk-middle-line",
                format!("{a}\n{big}\n{fin}\n").into_bytes(),
            ),
            (
                "multi-chunk-garbage-tail",
                format!("{a}\n{b}\n{}", &big[..big.len() - 7]).into_bytes(),
            ),
            ("multi-chunk-only-line", big.clone().into_bytes()),
        ]
    }

    #[test]
    fn rev_lines_are_forward_lines_reversed() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in tail_cases() {
            let path = dir.path().join(format!("{name}.jsonl"));
            std::fs::write(&path, &bytes).unwrap();
            let mut expected: Vec<Vec<u8>> =
                bytes.split(|b| *b == b'\n').map(<[u8]>::to_vec).collect();
            expected.reverse();
            assert_eq!(rev_lines(&path), expected, "{name}");
        }
        assert!(rev_lines(&dir.path().join("missing.jsonl")).is_empty());
    }

    #[test]
    fn tail_reads_match_a_full_forward_parse() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in tail_cases() {
            let path = dir.path().join(format!("{name}.jsonl"));
            std::fs::write(&path, &bytes).unwrap();
            let all = read_lines(&path).unwrap();

            // Every valid event, newest-first.
            let mut expected = all.clone();
            expected.reverse();
            let rev: Vec<_> = RevEvents::open(&path)
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(rev, expected, "{name}");

            assert_eq!(
                last_valid_line(&path).unwrap(),
                all.last().cloned(),
                "{name}"
            );
            let old_scan_tail = (
                all.last().map(|(seq, _)| seq + 1).unwrap_or(1),
                bytes.last().is_some_and(|b| *b != b'\n'),
            );
            assert_eq!(scan_tail(&path).unwrap(), old_scan_tail, "{name}");
        }
        let missing = dir.path().join("missing.jsonl");
        assert_eq!(last_valid_line(&missing).unwrap(), None);
        assert_eq!(scan_tail(&missing).unwrap(), (1, false));
    }

    #[test]
    fn stale_sessions_unchanged_by_tail_reads() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in tail_cases() {
            std::fs::write(dir.path().join(format!("{name}.jsonl")), bytes).unwrap();
        }
        std::fs::write(dir.path().join("ignored.resume"), "2").unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();

        // The pre-tail-read implementation: full parse, inspect the last event.
        let mut expected = Vec::new();
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let last = read_lines(&path).unwrap().into_iter().next_back();
            if matches!(last, Some((_, ref event)) if !matches!(event, AgentEvent::Done { .. })) {
                expected.push(path.file_stem().unwrap().to_str().unwrap().to_string());
            }
        }
        expected.sort();
        assert_eq!(journal.stale_sessions().unwrap(), expected);
        assert!(expected.contains(&"multi-chunk-garbage-tail".to_string()));
        assert!(!expected.contains(&"multi-chunk-middle-line".to_string()));
    }

    #[test]
    fn append_after_multi_chunk_torn_tail_isolates_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat-1.jsonl");
        let big = line(7, text(&"y".repeat(3 * TAIL_CHUNK)));
        std::fs::write(
            &path,
            format!("{}\n{}", line(6, text("a")), &big[..big.len() / 2]),
        )
        .unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        assert_eq!(journal.append("chat-1", &text("b")).unwrap(), 7);
        assert!(matches!(
            journal.last_event("chat-1").unwrap(),
            Some((7, AgentEvent::TextDelta { .. }))
        ));
        assert_eq!(journal.replay("chat-1", 0).unwrap().len(), 2);
    }

    #[test]
    fn non_utf8_tail_line_is_skipped_as_malformed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat-1.jsonl");
        let mut bytes = format!("{}\n", line(1, done())).into_bytes();
        // A torn write that split a multi-byte char.
        bytes
            .extend_from_slice(b"{\"seq\":2,\"event\":{\"type\":\"textDelta\",\"text\":\"\xE2\x82");
        std::fs::write(&path, bytes).unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        assert!(matches!(
            journal.last_event("chat-1").unwrap(),
            Some((1, AgentEvent::Done { .. }))
        ));
        assert!(journal.stale_sessions().unwrap().is_empty());
    }
}
