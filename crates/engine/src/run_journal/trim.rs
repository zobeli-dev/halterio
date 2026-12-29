//! Cutting journals down (docs/design/storage.md, "Run journals").
//!
//! A journal repeats, delta by delta, what the session's doc already holds,
//! and nothing reads a finished turn back: recovery looks at the last turn
//! (`sessions::turn_tail`, `ended_by_shutdown`) and at the provider session
//! the chat last ran in (`journal_harness_session`). So a background pass
//! keeps, of each journal that ends with a `Done`:
//!
//! - its last turn, whole (what a bug report needs), or once the session has
//!   been quiet for a week, only that turn's outline ([`Keep::Outline`]);
//! - the `Done` before it, which marks where the turn starts;
//! - the events that name the provider session, wherever they are.
//!
//! What recovery reads is the same before and after (tested in
//! `sessions.rs`), and seqs stay, so appends go on counting. A journal whose
//! turn is still open is never touched.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use halterio_proto::AgentEvent;
use tokio_util::sync::CancellationToken;

use super::{JournalError, RevLines, RunJournal, parse_line};

/// Boot settles first (recovery reads journals then, too).
const FIRST_SWEEP: Duration = Duration::from_secs(2 * 60);
const SWEEP_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// How long a session is quiet before its last turn is cut to an outline.
const QUIET: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// A rewrite that saves less than this isn't worth one.
const MIN_SAVING: u64 = 16 * 1024;

/// How much of the last turn stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// All of it.
    LastTurn,
    /// Its start, end, questions and steers, and the newest output.
    Outline,
}

/// What of the last turn an outline keeps, asked newest event first.
#[derive(Default)]
struct Outline {
    /// An event that isn't a subagent's was kept (`TurnTail::finished`).
    any: bool,
    /// One that shows the provider at work was (`TurnTail::reached_provider`).
    reached: bool,
}

impl Outline {
    fn keeps(&mut self, event: &AgentEvent) -> bool {
        // No wildcard: a new event has to say what it is here.
        let (always, reaches) = match event {
            AgentEvent::Subagent { .. } => return false,
            AgentEvent::SessionStarted { .. }
            | AgentEvent::InputResolved { .. }
            | AgentEvent::Error { .. }
            | AgentEvent::Done { .. } => (true, false),
            AgentEvent::InputRequested { .. }
            | AgentEvent::AssistantMessageCompleted { .. }
            | AgentEvent::Steered { .. } => (true, true),
            AgentEvent::TextDelta { text } | AgentEvent::ReasoningDelta { text } => {
                (false, !text.trim().is_empty())
            }
            AgentEvent::ToolCall { .. }
            | AgentEvent::ToolResult { .. }
            | AgentEvent::GeneratedImage { .. }
            | AgentEvent::Visual { .. }
            | AgentEvent::HtmlPage { .. } => (false, true),
            AgentEvent::ContextUsage { .. }
            | AgentEvent::PromptSuggestion { .. }
            | AgentEvent::Usage { .. }
            | AgentEvent::AvailableCommands { .. }
            | AgentEvent::LimitReached { .. }
            | AgentEvent::UserMessage { .. } => (false, false),
        };
        let keeps = always || !self.any || (reaches && !self.reached);
        self.any = true;
        self.reached |= reaches;
        keeps
    }
}

/// The search for the provider session, as `journal_harness_session` does it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Session {
    Wanted,
    /// A `Done` named it; the `SessionStarted` before it has the folder.
    Named,
    Found,
}

impl Session {
    /// Whether the search uses `event`.
    fn uses(&mut self, seq: u64, event: &AgentEvent) -> bool {
        let next = match (*self, event) {
            _ if seq == 0 => return false,
            (Session::Named, AgentEvent::SessionStarted { .. }) => Session::Found,
            (Session::Wanted, AgentEvent::SessionStarted { session_id, .. })
                if !session_id.is_empty() =>
            {
                Session::Found
            }
            (
                Session::Wanted,
                AgentEvent::Done {
                    session_id: Some(id),
                    ..
                },
            ) if !id.is_empty() => Session::Named,
            _ => return false,
        };
        *self = next;
        true
    }
}

/// The byte ranges of `path` to keep, first to last, each whole lines without
/// the last newline. `None`: there's nothing to cut (no journal, or its last
/// turn is open).
fn kept_ranges(path: &Path, keep: Keep) -> Result<Option<Vec<(u64, u64)>>, JournalError> {
    let Some(mut lines) = RevLines::open(path)? else {
        return Ok(None);
    };
    let mut ranges: Vec<(u64, u64)> = Vec::new();
    let mut outline = Outline::default();
    let mut session = Session::Wanted;
    let mut last = true;
    let mut in_turn = true;
    while let Some((start, raw)) = lines.next_line_at()? {
        let Some((seq, event)) = std::str::from_utf8(&raw)
            .ok()
            .and_then(|line| parse_line(path, line))
        else {
            continue;
        };
        let done = matches!(event, AgentEvent::Done { .. });
        if last && !done {
            return Ok(None);
        }
        let mut kept = in_turn
            && match keep {
                Keep::LastTurn => true,
                // The turn's own end isn't part of what happened in it.
                Keep::Outline => done || outline.keeps(&event),
            };
        if done && !last {
            in_turn = false;
        }
        last = false;
        kept |= session.uses(seq, &event);
        if kept {
            let end = start + raw.len() as u64;
            match ranges.last_mut() {
                Some(next) if next.0 == end + 1 => next.0 = start,
                _ => ranges.push((start, end)),
            }
        }
        if !in_turn && session == Session::Found {
            break;
        }
    }
    ranges.reverse();
    Ok((!ranges.is_empty()).then_some(ranges))
}

fn copy_ranges(from: &Path, to: &Path, ranges: &[(u64, u64)]) -> std::io::Result<()> {
    let mut source = std::fs::File::open(from)?;
    let modified = source.metadata()?.modified()?;
    let out = halterio_rpc::private_fs::private_open_options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(to)?;
    let mut out = std::io::BufWriter::new(out);
    for (start, end) in ranges {
        source.seek(SeekFrom::Start(*start))?;
        let copied = std::io::copy(&mut (&mut source).take(end - start), &mut out)?;
        if copied != end - start {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        out.write_all(b"\n")?;
    }
    let out = out.into_inner().map_err(|err| err.into_error())?;
    // The session was quiet since then, not since this rewrite.
    out.set_modified(modified)?;
    // On disk before it replaces the journal: a power cut leaves either one.
    out.sync_all()
}

impl RunJournal {
    /// Cut `chat_id`'s journal down to what `keep` says. Returns the bytes
    /// given back: 0 when its last turn is open, when there's little to
    /// save, or when something was appended meanwhile (the next pass gets it).
    pub fn trim(&self, chat_id: &str, keep: Keep) -> Result<u64, JournalError> {
        self.flush(chat_id);
        let path = self.path_for(chat_id);
        let size = || std::fs::metadata(&path).map(|meta| meta.len()).ok();
        let Some(before) = size() else {
            return Ok(0);
        };
        let Some(ranges) = kept_ranges(&path, keep)? else {
            return Ok(0);
        };
        let after: u64 = ranges.iter().map(|(start, end)| end - start + 1).sum();
        if after + MIN_SAVING > before {
            return Ok(0);
        }
        let tmp = path.with_extension("trim");
        let result = copy_ranges(&path, &tmp, &ranges).and_then(|()| {
            // Appends wait only for the swap, not for the copy.
            let mut files = self.lock();
            let waiting = files
                .get(chat_id)
                .is_some_and(|journal| !journal.batch.is_empty());
            if waiting || size() != Some(before) {
                return Ok(0);
            }
            // Its handle is on the old file; the next append opens the new.
            files.remove(chat_id);
            std::fs::rename(&tmp, &path)?;
            Ok(before - after)
        });
        if !matches!(result, Ok(1..)) {
            let _ = std::fs::remove_file(&tmp);
        }
        Ok(result?)
    }

    /// Every journal's id (sanitized), size and last change.
    fn journals(&self) -> std::io::Result<Vec<(String, u64, SystemTime)>> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&self.dir)?.flatten() {
            let path = entry.path();
            match path.extension().and_then(|ext| ext.to_str()) {
                Some("jsonl") => {}
                // A pass cut off mid-copy.
                Some("trim") => {
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                _ => continue,
            }
            let (Some(id), Ok(meta)) = (
                path.file_stem().and_then(|id| id.to_str()),
                entry.metadata(),
            ) else {
                continue;
            };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            found.push((id.to_owned(), meta.len(), modified));
        }
        Ok(found)
    }

    /// One pass over every journal. `seen` remembers what the last pass left,
    /// so an unchanged journal isn't read again.
    fn trim_all(
        &self,
        seen: &mut HashMap<String, (u64, Keep)>,
        now: SystemTime,
        stop: impl Fn() -> bool,
    ) -> Result<u64, JournalError> {
        let mut freed = 0;
        for (id, bytes, modified) in self.journals()? {
            if stop() {
                break;
            }
            let quiet = now.duration_since(modified).is_ok_and(|age| age >= QUIET);
            let keep = if quiet { Keep::Outline } else { Keep::LastTurn };
            if bytes < MIN_SAVING || seen.get(&id) == Some(&(bytes, keep)) {
                continue;
            }
            match self.trim(&id, keep) {
                Ok(saved) => {
                    freed += saved;
                    seen.insert(id, (bytes - saved, keep));
                }
                Err(error) => tracing::warn!(chat = %id, %error, "journal: couldn't trim"),
            }
        }
        Ok(freed)
    }
}

/// Trim every journal soon after start and every few hours, until `shutdown`.
pub fn spawn(journal: Arc<RunJournal>, shutdown: CancellationToken) {
    tokio::spawn(async move {
        let mut seen = HashMap::new();
        let mut wait = FIRST_SWEEP;
        loop {
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = tokio::time::sleep(wait) => {}
            }
            wait = SWEEP_INTERVAL;
            let (journal, stop) = (journal.clone(), shutdown.clone());
            let pass = tokio::task::spawn_blocking(move || {
                let freed = journal.trim_all(&mut seen, SystemTime::now(), || stop.is_cancelled());
                (freed, seen)
            })
            .await;
            let Ok((freed, back)) = pass else { return };
            seen = back;
            match freed {
                Ok(0) => {}
                Ok(freed) => tracing::info!(freed, "journals: finished turns trimmed"),
                Err(error) => tracing::warn!(%error, "journals: trim failed"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::{DoneStatus, HarnessId};

    fn started(id: &str) -> AgentEvent {
        AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "m".into(),
            tools: vec![],
            cwd: format!("/{id}"),
            session_id: id.into(),
            assistant_message_id: "a".into(),
        }
    }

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

    fn write(journal: &RunJournal, chat: &str, events: &[AgentEvent]) {
        for event in events {
            journal.append(chat, event).unwrap();
        }
    }

    fn events(journal: &RunJournal, chat: &str) -> Vec<AgentEvent> {
        let all = journal.replay(chat, 0).unwrap();
        all.into_iter().map(|(_, event)| event).collect()
    }

    /// Longer than [`MIN_SAVING`].
    fn long() -> AgentEvent {
        text(&"x".repeat(20 * 1024))
    }

    #[test]
    fn the_last_turn_stays_whole_and_seqs_go_on() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        // One provider session across three turns: its start is in the first.
        let all = [
            started("s"),
            long(),
            done(),
            long(),
            done(),
            text("last"),
            long(),
            done(),
        ];
        write(&journal, "c", &all);
        let before = std::fs::metadata(dir.path().join("c.jsonl")).unwrap().len();
        let freed = journal.trim("c", Keep::LastTurn).unwrap();
        let after = std::fs::metadata(dir.path().join("c.jsonl")).unwrap().len();
        assert_eq!(freed, before - after);
        assert_eq!(
            events(&journal, "c"),
            [started("s"), done(), text("last"), long(), done()]
        );
        // Again: nothing left to cut.
        assert_eq!(journal.trim("c", Keep::LastTurn).unwrap(), 0);
        assert_eq!(journal.append("c", &text("next")).unwrap(), 9);
        assert_eq!(journal.stale_sessions().unwrap(), ["c"]);
        assert!(!dir.path().join("c.trim").exists());
    }

    #[test]
    fn an_outline_drops_the_output_but_not_what_happened() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        let asked = AgentEvent::InputRequested {
            request_id: "q".into(),
            questions: vec![],
        };
        write(
            &journal,
            "c",
            &[
                started("s"),
                long(),
                long(),
                asked.clone(),
                long(),
                text("end"),
                done(),
            ],
        );
        assert!(journal.trim("c", Keep::Outline).unwrap() > 0);
        assert_eq!(
            events(&journal, "c"),
            [started("s"), asked, text("end"), done()]
        );
    }

    #[test]
    fn an_open_turn_is_never_cut() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        let all = [started("s"), long(), done(), long()];
        write(&journal, "c", &all);
        assert_eq!(journal.trim("c", Keep::Outline).unwrap(), 0);
        assert_eq!(events(&journal, "c"), all);
        assert_eq!(journal.trim("none", Keep::Outline).unwrap(), 0);
    }

    #[test]
    fn a_pass_outlines_quiet_sessions_and_clears_what_a_crash_left() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        for chat in ["fresh", "quiet"] {
            write(&journal, chat, &[started("s"), long(), long(), done()]);
        }
        let old = SystemTime::now() - QUIET - Duration::from_secs(60);
        let quiet = dir.path().join("quiet.jsonl");
        std::fs::File::options()
            .append(true)
            .open(&quiet)
            .unwrap()
            .set_modified(old)
            .unwrap();
        std::fs::write(dir.path().join("fresh.trim"), "half").unwrap();
        let mut seen = HashMap::new();
        let pass = |seen: &mut _| journal.trim_all(seen, SystemTime::now(), || false).unwrap();
        assert!(pass(&mut seen) > 0);
        assert_eq!(events(&journal, "fresh").len(), 4, "its last turn is whole");
        assert_eq!(events(&journal, "quiet").len(), 3);
        assert!(!dir.path().join("fresh.trim").exists());
        // It still counts as quiet.
        let modified = std::fs::metadata(&quiet).unwrap().modified().unwrap();
        assert!(
            modified
                .duration_since(old)
                .is_ok_and(|d| d < Duration::from_secs(5))
        );
        assert_eq!(pass(&mut seen), 0);
    }

    #[test]
    fn a_repeated_command_list_is_written_once() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        let none = AgentEvent::AvailableCommands { commands: vec![] };
        let some: AgentEvent = serde_json::from_value(serde_json::json!({
            "type": "availableCommands",
            "commands": [{ "name": "review", "description": "" }],
        }))
        .unwrap();
        write(
            &journal,
            "c",
            &[some.clone(), some.clone(), text("a"), some.clone()],
        );
        write(&journal, "c", &[none.clone(), some.clone()]);
        assert_eq!(events(&journal, "c"), [some.clone(), text("a"), none, some]);
    }
}
