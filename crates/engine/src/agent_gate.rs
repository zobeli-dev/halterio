//! A Read only or Can edit run stays held through Halterio's own tools
//! (security audit 2026-12-05, AG-1 / LO-1).
//!
//! The CLI sandboxes a run's shell and edits, but Halterio's MCP tools run
//! in the engine, outside any sandbox. So the engine keeps, per chat, the
//! level its live run is held to ([`RunRequest::enforced_sandbox`]), and
//! `rpc/agent_gate.rs` holds an agent's calls from such a chat to it: a new
//! chat gets at most that level and is marked here, so each of its runs is
//! held too; messages go only to the run's own tree; other computers, Cloud
//! computers, automations and Computer Use are out of reach.
//!
//! Marks are the one record of "this chat runs held" (AG-1, AG-9 and the
//! review's F1-5, F2-15): a chat a held agent started or sent a run to, a
//! chat an automation started at Read only or Can edit, and a held chat whose
//! agent arranged a later turn for itself (a watcher, a queued message, a
//! goal), so that turn stays held after the run ends. Marks only narrow, are kept on disk
//! ([`Enforcement::persist_at`], `held-chats.json` in the profile's folder)
//! so they outlive the engine, and only the host sets them: nothing on the
//! wire does. The person's own Read only (no host mark) is not one.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use halterio_proto::{RunRequest, SANDBOX_ENFORCED_ENV, SandboxLevel};
use serde::{Deserialize, Serialize};

/// File name of the persisted marks inside the profile's folder.
pub const HELD_CHATS_FILE: &str = "held-chats.json";

/// How much a level allows: Read only < Can edit < Full access.
pub fn rank(level: SandboxLevel) -> u8 {
    match level {
        SandboxLevel::ReadOnly => 0,
        SandboxLevel::WorkspaceWrite => 1,
        SandboxLevel::DangerFullAccess => 2,
    }
}

/// `level`, or `cap` when that allows less.
pub fn at_most(level: SandboxLevel, cap: SandboxLevel) -> SandboxLevel {
    if rank(level) <= rank(cap) { level } else { cap }
}

/// Is `path` inside `folder` (or `folder` itself)? Resolved on disk when
/// both exist (a symlink can't lead out), lexically otherwise.
pub fn within(path: &str, folder: &str) -> bool {
    if path.is_empty() || folder.is_empty() {
        return false;
    }
    let resolve = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| normalize(Path::new(p)));
    let (path, folder) = (resolve(path), resolve(folder));
    path.is_absolute() && path.starts_with(folder)
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The levels this engine holds chats to.
#[derive(Clone, Default)]
pub struct Enforcement {
    inner: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    /// Chats whose live run is held to a level.
    live: HashMap<String, Live>,
    /// Chats held from now on, and the held chat that started them.
    marked: BTreeMap<String, Mark>,
    /// Held runs that may write, counted as each starts and ends, and the
    /// last count of each chat ([`Enforcement::edited_since`]).
    edits: u64,
    edited: HashMap<String, u64>,
    /// Where the marks are kept ([`Enforcement::persist_at`]).
    file: Option<PathBuf>,
}

struct Live {
    level: SandboxLevel,
    /// The run's working folder: where a Can edit run may write.
    cwd: String,
    /// Runs started and not yet ended (one at a time, but a start may
    /// overtake the previous run's end).
    runs: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Mark {
    level: SandboxLevel,
    /// The held chat whose agent started this one (its tree's parent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by: Option<String>,
}

impl State {
    /// Hold `chat` to `level` (the stricter one if it was marked already);
    /// the first parent recorded stays. Whether anything changed.
    fn mark(&mut self, chat: &str, level: SandboxLevel, by: Option<&str>) -> bool {
        let next = match self.marked.get(chat) {
            Some(mark) => Mark {
                level: at_most(mark.level, level),
                by: mark.by.clone().or_else(|| by.map(str::to_owned)),
            },
            None => Mark {
                level,
                by: by.map(str::to_owned),
            },
        };
        if self.marked.get(chat) == Some(&next) {
            return false;
        }
        self.marked.insert(chat.to_owned(), next);
        true
    }

    fn note_edit(&mut self, chat: &str) {
        self.edits += 1;
        self.edited.insert(chat.to_owned(), self.edits);
    }

    fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        let written = serde_json::to_vec_pretty(&self.marked)
            .map_err(std::io::Error::other)
            .and_then(|bytes| halterio_rpc::private_fs::write_private_atomic(file, &bytes));
        if let Err(err) = written {
            tracing::warn!(file = %file.display(), error = %err, "couldn't keep the held chats");
        }
    }
}

impl Enforcement {
    fn state(&self) -> MutexGuard<'_, State> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The level `chat`'s agent is held to: its live run's, else the one
    /// the agent that started it handed down. `None`: not held.
    pub fn level_of(&self, chat: &str) -> Option<SandboxLevel> {
        let state = self.state();
        let live = state.live.get(chat).map(|live| live.level);
        let marked = state.marked.get(chat).map(|mark| mark.level);
        match (live, marked) {
            (Some(a), Some(b)) => Some(at_most(a, b)),
            (a, b) => a.or(b),
        }
    }

    /// How far the count of held runs that may write is, for
    /// [`Self::edited_since`]. It starts over with the engine.
    pub fn edits(&self) -> u64 {
        self.state().edits
    }

    /// Whether a run of `chat` held to Can edit is going, or was after
    /// `edits` was read. A run held for itself alone (an automation's message
    /// that brings outside text) leaves no mark, but what it wrote stays.
    pub fn edited_since(&self, chat: &str, edits: u64) -> bool {
        let state = self.state();
        state.edited.get(chat).is_some_and(|at| *at > edits)
            || state
                .live
                .get(chat)
                .is_some_and(|live| live.level != SandboxLevel::ReadOnly)
    }

    /// Whether the host holds every run of `chat` to a level.
    pub fn is_marked(&self, chat: &str) -> bool {
        self.state().marked.contains_key(chat)
    }

    /// The working folder of `chat`'s live held run.
    pub fn folder_of(&self, chat: &str) -> Option<String> {
        self.state().live.get(chat).map(|live| live.cwd.clone())
    }

    /// The held chat that started `chat`, when one did.
    pub fn started_by(&self, chat: &str) -> Option<String> {
        self.state().marked.get(chat).and_then(|mark| mark.by.clone())
    }

    /// Keep the marks in `file` from now on, adding the ones it already
    /// holds (a mark made before this call stays, at the stricter level).
    pub fn persist_at(&self, file: PathBuf) {
        let kept: BTreeMap<String, Mark> = match halterio_rpc::private_fs::read_private(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                tracing::warn!(file = %file.display(), error = %err, "unreadable held chats");
                BTreeMap::new()
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(err) => {
                tracing::warn!(file = %file.display(), error = %err, "couldn't read the held chats");
                BTreeMap::new()
            }
        };
        let mut state = self.state();
        for (chat, mark) in kept {
            state.mark(&chat, mark.level, mark.by.as_deref());
        }
        state.file = Some(file);
        state.save();
    }

    /// `chat` was started (or sent a run) by `by`'s agent, held to `level`:
    /// each of its runs is held to it (the stricter one if it was marked
    /// already).
    pub fn mark(&self, chat: &str, level: SandboxLevel, by: &str) {
        let mut state = self.state();
        if state.mark(chat, level, Some(by)) {
            state.save();
        }
    }

    /// Hold every later run of `chat` to at most `level` (an automation
    /// started it there, AG-9).
    pub fn hold(&self, chat: &str, level: SandboxLevel) {
        let mut state = self.state();
        if state.mark(chat, level, None) {
            state.save();
        }
    }

    /// A run of `chat` starts: a marked chat's run is held to its mark (and
    /// says so to the harness, [`SANDBOX_ENFORCED_ENV`]), and a held run is
    /// recorded until the returned guard drops. A later turn the held agent
    /// arranges for itself (a watcher's wake, a queued message, a goal) is
    /// held by the mark the gate adds when it asks (`rpc/agent_gate.rs`,
    /// F1-5, F2-15), not by this run.
    pub fn run_started(&self, chat: &str, request: &mut RunRequest) -> HeldRun {
        let mark = self.state().marked.get(chat).cloned();
        if let Some(mark) = mark {
            request.sandbox = at_most(request.sandbox, mark.level);
            request
                .env
                .insert(SANDBOX_ENFORCED_ENV.to_owned(), "1".to_owned());
        }
        let held = request.enforced_sandbox();
        let edits = held.is_some_and(|level| level != SandboxLevel::ReadOnly);
        if let Some(level) = held {
            let mut state = self.state();
            if edits {
                state.note_edit(chat);
            }
            let live = state.live.entry(chat.to_owned()).or_insert(Live {
                level,
                cwd: String::new(),
                runs: 0,
            });
            live.level = level;
            live.cwd = request.cwd.clone();
            live.runs += 1;
        }
        HeldRun {
            enforcement: self.clone(),
            chat: chat.to_owned(),
            held: held.is_some(),
            edits,
        }
    }
}

/// A held run in progress ([`Enforcement::run_started`]).
pub struct HeldRun {
    enforcement: Enforcement,
    chat: String,
    held: bool,
    /// It may write.
    edits: bool,
}

impl Drop for HeldRun {
    fn drop(&mut self) {
        if !self.held {
            return;
        }
        let mut state = self.enforcement.state();
        if self.edits {
            state.note_edit(&self.chat);
        }
        if let Some(live) = state.live.get_mut(&self.chat) {
            live.runs = live.runs.saturating_sub(1);
            if live.runs == 0 {
                state.live.remove(&self.chat);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(sandbox: SandboxLevel) -> RunRequest {
        serde_json::from_value(serde_json::json!({
            "prompt": "go", "cwd": "/work/repo", "sandbox": sandbox,
        }))
        .unwrap()
    }

    #[test]
    fn a_held_run_is_known_until_it_ends() {
        let enforcement = Enforcement::default();
        let mut free = request(SandboxLevel::WorkspaceWrite);
        let run = enforcement.run_started("plain", &mut free);
        assert_eq!(enforcement.level_of("plain"), None, "an ordinary chat's Can edit holds nothing");
        drop(run);

        let mut read_only = request(SandboxLevel::ReadOnly);
        let run = enforcement.run_started("ro", &mut read_only);
        assert_eq!(enforcement.level_of("ro"), Some(SandboxLevel::ReadOnly));
        assert_eq!(enforcement.folder_of("ro").as_deref(), Some("/work/repo"));
        drop(run);
        assert_eq!(enforcement.level_of("ro"), None);
    }

    #[test]
    fn a_held_run_that_may_write_is_remembered_after_it_ends() {
        let enforcement = Enforcement::default();
        let mut held = request(SandboxLevel::WorkspaceWrite);
        held.env.insert(SANDBOX_ENFORCED_ENV.to_owned(), "1".to_owned());
        let before = enforcement.edits();
        let run = enforcement.run_started("auto", &mut held);
        let during = enforcement.edits();
        assert!(enforcement.edited_since("auto", during), "it is still going");
        drop(run);
        assert!(enforcement.edited_since("auto", before));
        assert!(enforcement.edited_since("auto", during), "it wrote until it ended");
        assert!(!enforcement.edited_since("auto", enforcement.edits()));
        assert!(!enforcement.edited_since("other", 0));

        // Neither one that only reads, nor one nothing holds.
        let mut reads = request(SandboxLevel::ReadOnly);
        let _reads = enforcement.run_started("ro", &mut reads);
        let mut free = request(SandboxLevel::DangerFullAccess);
        let _free = enforcement.run_started("free", &mut free);
        assert!(!enforcement.edited_since("ro", 0) && !enforcement.edited_since("free", 0));
    }

    #[test]
    fn a_marked_chat_runs_held_whatever_its_request_says() {
        let enforcement = Enforcement::default();
        enforcement.mark("kid", SandboxLevel::WorkspaceWrite, "parent");
        let mut full = request(SandboxLevel::DangerFullAccess);
        let _run = enforcement.run_started("kid", &mut full);
        assert_eq!(full.sandbox, SandboxLevel::WorkspaceWrite);
        assert_eq!(full.enforced_sandbox(), Some(SandboxLevel::WorkspaceWrite));
        assert_eq!(enforcement.started_by("kid").as_deref(), Some("parent"));
        // A second mark only ever narrows.
        enforcement.mark("kid", SandboxLevel::DangerFullAccess, "other");
        assert_eq!(enforcement.level_of("kid"), Some(SandboxLevel::WorkspaceWrite));
        enforcement.mark("kid", SandboxLevel::ReadOnly, "parent");
        assert_eq!(enforcement.level_of("kid"), Some(SandboxLevel::ReadOnly));
    }

    #[test]
    fn a_held_chat_stays_held_once_held() {
        let enforcement = Enforcement::default();
        // Held while it runs, nothing after: a run alone leaves no mark.
        let mut auto = request(SandboxLevel::WorkspaceWrite);
        auto.env.insert(SANDBOX_ENFORCED_ENV.to_owned(), "1".to_owned());
        drop(enforcement.run_started("auto", &mut auto));
        assert_eq!(enforcement.level_of("auto"), None);
        // Held (the gate does this when it schedules its own next turn): a
        // later turn runs held, even at Full access.
        enforcement.hold("auto", SandboxLevel::WorkspaceWrite);
        let mut wake = request(SandboxLevel::DangerFullAccess);
        let _run = enforcement.run_started("auto", &mut wake);
        assert_eq!(wake.enforced_sandbox(), Some(SandboxLevel::WorkspaceWrite));
    }

    #[test]
    fn marks_outlive_the_engine_and_only_narrow() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(HELD_CHATS_FILE);
        let first = Enforcement::default();
        first.persist_at(file.clone());
        first.hold("auto", SandboxLevel::WorkspaceWrite);
        first.mark("kid", SandboxLevel::ReadOnly, "auto");
        first.hold("auto", SandboxLevel::DangerFullAccess);

        let second = Enforcement::default();
        second.hold("auto", SandboxLevel::ReadOnly);
        second.persist_at(file.clone());
        assert_eq!(second.level_of("auto"), Some(SandboxLevel::ReadOnly), "stricter wins");
        assert_eq!(second.level_of("kid"), Some(SandboxLevel::ReadOnly));
        assert_eq!(second.started_by("kid").as_deref(), Some("auto"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn levels_and_folders_compare() {
        use SandboxLevel::*;
        assert_eq!(at_most(DangerFullAccess, WorkspaceWrite), WorkspaceWrite);
        assert_eq!(at_most(ReadOnly, WorkspaceWrite), ReadOnly);
        // A rooted path without a drive is not absolute on Windows. Keep
        // these children nonexistent to exercise the lexical comparison.
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let sibling = dir.path().join("repository");
        let folder = repo.to_str().unwrap();
        assert!(within(repo.join("sub").to_str().unwrap(), folder));
        assert!(within(folder, folder));
        assert!(!within(repo.join("../other").to_str().unwrap(), folder));
        assert!(!within(sibling.to_str().unwrap(), folder));
        assert!(!within("~", folder));
        assert!(!within("", folder));
    }
}
