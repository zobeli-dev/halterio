//! Settings → Storage (IM25, `halterio_proto::storage`): what Halterio keeps
//! on this computer, measured when someone asks (`GetStorageUsage`), and the
//! cleanup it offers (`CleanUpStorage`). Nothing here runs at start or on a
//! timer, and nothing is removed unless the person confirmed that item.
//!
//! Sizes are apparent file sizes, summed over a walk that never follows
//! symlinks, on the blocking pool.
//!
//! Worktrees: the linked worktrees this computer's sessions work in, those in
//! Recently deleted, those of sessions removed for good, and any other found
//! under the worktree folder. A cleanup removes only settled sessions' and
//! those gone ones, and each through `RemoveChatWorktree`'s own path
//! (`crate::chat_checkout`) without `force`, so a worktree with uncommitted
//! changes or commits on no other branch stays, with the reason. On top of
//! those guards a worktree Halterio didn't make (not under its worktree
//! folder and not on a `halterio/` branch), a project's own folder, a
//! settled session's worktree while that session still works, and a gone
//! one that changed in the last ten minutes are never offered.
//!
//! "Gone" needs positive evidence. The worktree folder is shared by every
//! Halterio on the computer (an installed app and a Dev app, or a local and
//! a signed-in profile), so a worktree no session of this engine's profile
//! knows may well be another one's, live. Only a worktree this profile saw
//! in Recently deleted, for one of this computer's sessions
//! ([`note_trashed_worktrees`], called by `crate::session_trash`), counts as
//! gone once that session is neither in Recently deleted nor a session any
//! more. Every other worktree found under the folder is listed as unknown and
//! never offered.
//!
//! Journals: one per session that ran here (`crate::run_journal`). Those of
//! sessions that exist nowhere (no session row, not in Recently deleted) are
//! offered once this computer has the account's latest sessions.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use halterio_proto::storage::{
    AgentFiles, Cleanable, CleanupRequest, CleanupResult, KeptWorktree, SizedPath, StorageUsage,
    WorktreeOwner, WorktreeUsage,
};

use crate::DocHost;
use crate::repos::Repos;
use crate::sessions::SessionsEngine;
use crate::uploads::Uploads;
use crate::workspace_host::{WorkspaceHost, linked_worktree_root};

/// What a walk found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirSize {
    pub bytes: u64,
    pub files: u64,
}

/// The apparent size of everything under `path` (a file counts as itself).
/// Symlinks count as links, never followed; unreadable entries are skipped.
pub fn dir_size(path: &Path) -> DirSize {
    let mut size = DirSize::default();
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return size;
    };
    if !meta.is_dir() {
        size.bytes = meta.len();
        size.files = 1;
        return size;
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                size.bytes += meta.len();
                size.files += 1;
            }
        }
    }
    size
}

fn sized(path: &Path) -> SizedPath {
    let size = dir_size(path);
    SizedPath {
        path: path.display().to_string(),
        bytes: size.bytes,
        files: size.files,
    }
}

/// What the engine lends a measurement or a cleanup.
#[derive(Clone, Copy)]
pub struct Storage<'a> {
    pub workspace: &'a WorkspaceHost,
    pub doc_host: &'a DocHost,
    pub repos: &'a Repos,
    pub sessions: &'a SessionsEngine,
    pub uploads: &'a Uploads,
}

/// A worktree's place, before it is measured or checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    pub owner: WorktreeOwner,
    pub session_id: Option<String>,
    pub title: Option<String>,
}

/// A session row as [`owners`] needs it.
pub struct SessionPlace<'a> {
    pub id: &'a str,
    pub title: Option<&'a str>,
    pub settled: bool,
    pub cwd: PathBuf,
}

fn rank(owner: WorktreeOwner) -> u8 {
    match owner {
        WorktreeOwner::Active => 4,
        WorktreeOwner::Settled => 3,
        WorktreeOwner::RecentlyDeleted => 2,
        WorktreeOwner::Gone => 1,
        WorktreeOwner::Unknown => 0,
    }
}

/// Who each worktree belongs to. `key` names a folder however it was
/// written (canonical where it exists); `is_worktree` says whether a folder
/// is a linked worktree. A session that isn't settled wins over settled
/// ones, those over Recently deleted, those over `deleted` (worktrees of
/// sessions this profile saw removed: `Gone`), and a worktree only `scanned`
/// (found under the worktree folder, nobody here knows it) is `Unknown`.
pub fn owners(
    sessions: &[SessionPlace<'_>],
    trashed: &[(String, PathBuf)],
    deleted: &[(String, PathBuf)],
    scanned: &[PathBuf],
    key: impl Fn(&Path) -> PathBuf,
    is_worktree: impl Fn(&Path) -> bool,
) -> Vec<Candidate> {
    let mut found: Vec<Candidate> = Vec::new();
    let mut at: HashMap<PathBuf, usize> = HashMap::new();
    let mut put = |path: &Path, owner: WorktreeOwner, id: Option<&str>, title: Option<&str>| {
        let entry = Candidate {
            path: path.to_path_buf(),
            owner,
            session_id: id.map(str::to_owned),
            title: title.map(str::to_owned),
        };
        match at.get(&key(path)) {
            Some(&ix) if rank(found[ix].owner) >= rank(owner) => {}
            Some(&ix) => found[ix] = entry,
            None => {
                at.insert(key(path), found.len());
                found.push(entry);
            }
        }
    };
    for session in sessions {
        if is_worktree(&session.cwd) {
            let owner = if session.settled {
                WorktreeOwner::Settled
            } else {
                WorktreeOwner::Active
            };
            put(&session.cwd, owner, Some(session.id), session.title);
        }
    }
    for (id, cwd) in trashed {
        if is_worktree(cwd) {
            put(cwd, WorktreeOwner::RecentlyDeleted, Some(id), None);
        }
    }
    for (id, path) in deleted {
        if is_worktree(path) {
            put(path, WorktreeOwner::Gone, Some(id), None);
        }
    }
    for path in scanned {
        put(path, WorktreeOwner::Unknown, None, None);
    }
    found
}

/// The profile's record of worktrees whose sessions it saw in Recently
/// deleted (`<store root>/deleted-worktrees.json`, beside `journals/`).
const DELETED_BOOK: &str = "deleted-worktrees.json";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeletedWorktree {
    session_id: String,
    path: PathBuf,
}

fn deleted_book(journal_dir: &Path) -> PathBuf {
    journal_dir
        .parent()
        .unwrap_or(journal_dir)
        .join(DELETED_BOOK)
}

fn read_book(book: &Path) -> Vec<DeletedWorktree> {
    std::fs::read(book)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_book(book: &Path, rows: &[DeletedWorktree]) {
    let tmp = book.with_extension("json.tmp");
    let written = serde_json::to_vec(rows)
        .map_err(std::io::Error::other)
        .and_then(|bytes| std::fs::write(&tmp, bytes))
        .and_then(|()| std::fs::rename(&tmp, book));
    if let Err(error) = written {
        tracing::warn!(path = %book.display(), %error, "storage: couldn't write the deleted worktrees record");
    }
}

/// `(session id, path)` of each worktree recorded by
/// [`note_deleted_worktrees`] in the profile whose journals are in
/// `journal_dir`.
pub fn deleted_worktrees(journal_dir: &Path) -> Vec<(String, PathBuf)> {
    read_book(&deleted_book(journal_dir))
        .into_iter()
        .map(|row| (row.session_id, row.path))
        .collect()
}

/// Record `rows` (session id, its working folder) as worktrees of this
/// computer's sessions seen in Recently deleted. Writes only when something
/// is new.
pub fn note_deleted_worktrees(journal_dir: &Path, rows: &[(String, PathBuf)]) {
    if rows.is_empty() {
        return;
    }
    let book = deleted_book(journal_dir);
    let mut known = read_book(&book);
    let before = known.len();
    for (id, path) in rows {
        let row = DeletedWorktree {
            session_id: id.clone(),
            path: path.clone(),
        };
        if !known.contains(&row) {
            known.push(row);
        }
    }
    if known.len() != before {
        write_book(&book, &known);
    }
}

/// Drop the record of worktrees that no longer exist.
fn prune_deleted_worktrees(journal_dir: &Path) {
    let book = deleted_book(journal_dir);
    let mut known = read_book(&book);
    let before = known.len();
    known.retain(|row| row.path.exists());
    if known.len() != before {
        write_book(&book, &known);
    }
}

/// Settings → Storage's evidence that a worktree's session was removed for
/// good: every session of `device` in Recently deleted with a working folder
/// (not a scratch folder) is noted, so its worktree can be offered once the
/// session is gone. `crate::session_trash` calls this on its sweep and before
/// a purge.
pub fn note_trashed_worktrees(
    workspace: &WorkspaceHost,
    sessions: &SessionsEngine,
    device: &str,
) {
    let rows: Vec<(String, PathBuf)> = workspace
        .trashed_cwds()
        .into_iter()
        .filter(|(_, owner, cwd)| {
            owner == device && !halterio_proto::projectless::is_scratch_cwd(cwd)
        })
        .filter_map(|(id, _, cwd)| {
            Some((id, crate::repos::chat_cwd_path(&cwd, Path::new("")).ok()?))
        })
        .collect();
    note_deleted_worktrees(sessions.run_journal().dir(), &rows);
}

/// Linked worktrees directly under `root/<repo>/` (where Halterio puts them).
pub fn scan_worktree_root(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(repos) = std::fs::read_dir(root) else {
        return out;
    };
    for repo in repos.flatten() {
        let Ok(names) = std::fs::read_dir(repo.path()) else {
            continue;
        };
        for name in names.flatten() {
            let path = name.path();
            if linked_worktree_root(&path).is_some() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// What a person reads for `refusal`'s reasons.
fn kept_reason(checkout: &crate::chat_checkout::Checkout) -> String {
    let mut reasons = Vec::new();
    if checkout.dirty {
        let files = checkout.diff_stat.files;
        reasons.push(match files {
            0 | 1 => "it has uncommitted changes".to_string(),
            n => format!("it has uncommitted changes in {n} files"),
        });
    }
    if let Some(n) = checkout.unmerged.filter(|n| *n > 0) {
        reasons.push(match n {
            1 => "1 commit isn\u{2019}t on any other branch".to_string(),
            n => format!("{n} commits aren\u{2019}t on any other branch"),
        });
    }
    if reasons.is_empty() {
        return "Other sessions still work in it".into();
    }
    let joined = reasons.join(", and ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => joined,
    }
}

/// The plan both calls share: every worktree with its owner, and for a
/// settled or gone one, why a cleanup would keep it.
struct Plan {
    worktrees: Vec<(Candidate, Option<String>, Option<String>)>,
    orphan_journals: Vec<String>,
    in_sync: bool,
}

impl<'a> Storage<'a> {
    fn device_id(&self) -> &str {
        self.doc_host.device_id()
    }

    async fn plan(&self) -> Plan {
        let device = self.device_id().to_owned();
        let in_sync = self.workspace.in_sync();
        let chats = self.workspace.read_chats().unwrap_or_default();
        let trashed = self.workspace.trashed_cwds();
        let scratch = self.repos.scratch_root();
        let places: Vec<(String, Option<String>, bool, PathBuf)> = chats
            .iter()
            .filter(|chat| chat.device_id == device)
            .filter_map(|chat| {
                let cwd = chat.cwd.as_deref().filter(|cwd| !cwd.is_empty())?;
                let path = crate::repos::chat_cwd_path(cwd, &scratch).ok()?;
                Some((chat.id.clone(), chat.title.clone(), chat.archived, path))
            })
            .collect();
        let trashed: Vec<(String, PathBuf)> = trashed
            .into_iter()
            .filter(|(_, owner, _)| *owner == device)
            .filter_map(|(id, _, cwd)| {
                Some((id, crate::repos::chat_cwd_path(&cwd, &scratch).ok()?))
            })
            .collect();
        // Worktrees of sessions this profile saw in Recently deleted, now
        // neither there nor a session any more.
        let still_known: HashSet<&str> = chats
            .iter()
            .map(|chat| chat.id.as_str())
            .chain(trashed.iter().map(|(id, _)| id.as_str()))
            .collect();
        let journal_dir = self.sessions.run_journal().dir().to_path_buf();
        let deleted: Vec<(String, PathBuf)> = deleted_worktrees(&journal_dir)
            .into_iter()
            .filter(|(id, _)| !still_known.contains(id.as_str()))
            .collect();
        let root = self.repos.worktrees_root();
        let projects: Vec<PathBuf> = self
            .workspace
            .read_spaces()
            .unwrap_or_default()
            .into_iter()
            .filter(|space| space.device_id == device)
            .map(|space| canonical(Path::new(&space.path)))
            .collect();
        let (candidates, root, working) = tokio::task::spawn_blocking(move || {
            let sessions: Vec<SessionPlace<'_>> = places
                .iter()
                .map(|(id, title, settled, cwd)| SessionPlace {
                    id,
                    title: title.as_deref(),
                    settled: *settled,
                    cwd: cwd.clone(),
                })
                .collect();
            let scanned = scan_worktree_root(&root);
            let found = owners(&sessions, &trashed, &deleted, &scanned, canonical, |path| {
                linked_worktree_root(path).is_some()
            });
            // Every session of this computer by the folder it works in.
            let mut working: HashMap<PathBuf, Vec<String>> = HashMap::new();
            for (id, _, _, cwd) in &places {
                working.entry(canonical(cwd)).or_default().push(id.clone());
            }
            (found, canonical(&root), working)
        })
        .await
        .unwrap_or_default();

        let mut worktrees = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            let in_it = working
                .get(&canonical(&candidate.path))
                .map(Vec::as_slice)
                .unwrap_or_default();
            let (branch, kept) = self
                .judge(&candidate, in_it, &root, &projects, in_sync)
                .await;
            worktrees.push((candidate, branch, kept));
        }

        let mut known: HashSet<String> = chats
            .iter()
            .map(|chat| crate::run_journal::sanitize_id(&chat.id))
            .collect();
        known.extend(
            self.workspace
                .trashed_sessions()
                .iter()
                .map(|row| crate::run_journal::sanitize_id(&row.session_id)),
        );
        let journals = self.sessions.run_journal();
        let dir = journals.dir().to_path_buf();
        let mut orphan_journals: Vec<String> = if in_sync {
            tokio::task::spawn_blocking(move || journal_ids(&dir))
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|id| !known.contains(id))
                .collect()
        } else {
            Vec::new()
        };
        orphan_journals.retain(|id| !self.sessions.turn_in_flight(id));
        Plan {
            worktrees,
            orphan_journals,
            in_sync,
        }
    }

    /// The branch, and why a cleanup keeps this worktree (`None`: it may go).
    /// `in_it`: the ids of this computer's sessions that work in it.
    async fn judge(
        &self,
        candidate: &Candidate,
        in_it: &[String],
        root: &Path,
        projects: &[PathBuf],
        in_sync: bool,
    ) -> (Option<String>, Option<String>) {
        if candidate.owner == WorktreeOwner::Unknown {
            // Another Halterio on this computer (another profile, or a Dev
            // app with its own data) may have a session in it.
            return (
                current_branch(self.repos, &candidate.path).await,
                Some("No session here knows it".into()),
            );
        }
        let offered = matches!(
            candidate.owner,
            WorktreeOwner::Settled | WorktreeOwner::Gone
        );
        if !offered {
            return (current_branch(self.repos, &candidate.path).await, None);
        }
        // A reopen from another computer may not have landed yet.
        if !in_sync {
            return (
                current_branch(self.repos, &candidate.path).await,
                Some("Waiting for this computer to sync with your account".into()),
            );
        }
        // Settling doesn't stop a session.
        if in_it.iter().any(|id| {
            self.sessions.turn_in_flight(id) || self.sessions.holds_background_work(id)
        }) {
            return (
                current_branch(self.repos, &candidate.path).await,
                Some("Its session is still working".into()),
            );
        }
        // A session's worktree is made just before its session row: one that
        // new may be a session starting.
        if candidate.owner == WorktreeOwner::Gone && changed_within(&candidate.path, FRESH) {
            return (
                current_branch(self.repos, &candidate.path).await,
                Some("Made a moment ago; a session may be starting in it".into()),
            );
        }
        let path = canonical(&candidate.path);
        if projects.iter().any(|project| *project == path) {
            return (
                current_branch(self.repos, &candidate.path).await,
                Some("It\u{2019}s a project\u{2019}s folder".into()),
            );
        }
        let checkout = match crate::chat_checkout::inspect(self.repos, &candidate.path).await {
            Ok(checkout) => checkout,
            Err(error) => {
                tracing::debug!(path = %candidate.path.display(), %error, "storage: couldn't check a worktree");
                return (None, Some("Couldn\u{2019}t check it with git".into()));
            }
        };
        let branch = checkout.branch.clone();
        let made_here = path.starts_with(root)
            || branch
                .as_deref()
                .is_some_and(|b| b.starts_with("halterio/"));
        if !made_here {
            return (branch, Some("Halterio didn\u{2019}t make it".into()));
        }
        // Several settled sessions in one worktree: `chat_checkout::remove`
        // refuses it, so it isn't offered.
        let sharing: Vec<String> = match &candidate.session_id {
            Some(id) => in_it.iter().filter(|other| *other != id).cloned().collect(),
            None => Vec::new(),
        };
        let kept = crate::chat_checkout::refusal(&checkout, &sharing, false)
            .map(|_| kept_reason(&checkout));
        (branch, kept)
    }

    /// `GetStorageUsage`.
    pub async fn measure(&self) -> StorageUsage {
        let plan = self.plan().await;
        let (database_path, reclaimable) = {
            let workspace = self.workspace.clone();
            tokio::task::spawn_blocking(move || workspace.store_usage())
                .await
                .unwrap_or((None, 0))
        };
        let journals_dir = self.sessions.run_journal().dir().to_path_buf();
        let uploads = self.uploads.clone();
        let logs_dir = self.repos.data_dir().join("logs");
        let installs = tokio::task::spawn_blocking(measure_installs);
        let orphan_ids = plan.orphan_journals.clone();
        let worktree_paths: Vec<PathBuf> = plan
            .worktrees
            .iter()
            .map(|(c, _, _)| c.path.clone())
            .collect();
        let measured = tokio::task::spawn_blocking(move || {
            let database = database_path
                .map(|db| {
                    let mut size = sized(&db);
                    for suffix in ["-wal", "-shm"] {
                        let side = dir_size(Path::new(&format!("{}{suffix}", db.display())));
                        size.bytes += side.bytes;
                        size.files += side.files;
                    }
                    size
                })
                .unwrap_or_default();
            let journals = sized(&journals_dir);
            let orphans = orphan_ids.iter().fold(Cleanable::default(), |mut all, id| {
                all.count += 1;
                all.bytes += journal_files(&journals_dir, id)
                    .iter()
                    .map(|path| dir_size(path).bytes)
                    .sum::<u64>();
                all
            });
            let (staging_count, staging_bytes) = uploads.abandoned_staging();
            let uploads = sized(uploads.dir());
            let logs = sized(&logs_dir);
            let worktrees: Vec<u64> = worktree_paths.iter().map(|p| dir_size(p).bytes).collect();
            let agent_files = agent_files(&crate::repos::home_dir());
            (
                database,
                journals,
                orphans,
                uploads,
                Cleanable {
                    count: staging_count,
                    bytes: staging_bytes,
                },
                logs,
                worktrees,
                agent_files,
            )
        })
        .await;
        let Ok((
            database,
            journals,
            orphan_journals,
            uploads,
            upload_staging,
            logs,
            sizes,
            agent_files,
        )) = measured
        else {
            return StorageUsage::default();
        };
        let (agent_installs, unused_installs) = installs.await.unwrap_or_default();
        let worktrees = plan
            .worktrees
            .into_iter()
            .zip(sizes)
            .map(|((candidate, branch, kept), bytes)| WorktreeUsage {
                path: candidate.path.display().to_string(),
                bytes,
                owner: candidate.owner,
                session_id: candidate.session_id,
                title: candidate.title,
                branch,
                kept,
            })
            .collect();
        StorageUsage {
            measured_at_ms: chrono::Utc::now().timestamp_millis(),
            database,
            database_reclaimable: reclaimable,
            journals,
            orphan_journals,
            uploads,
            upload_staging,
            logs,
            agent_installs,
            unused_installs,
            worktrees,
            agent_files,
            in_sync: plan.in_sync,
        }
    }

    /// `CleanUpStorage`: remove what was confirmed, each item checked again.
    pub async fn clean_up(&self, request: CleanupRequest) -> CleanupResult {
        let mut result = CleanupResult::default();
        let plan = self.plan().await;
        let by_path: HashMap<PathBuf, &(Candidate, Option<String>, Option<String>)> = plan
            .worktrees
            .iter()
            .map(|entry| (canonical(&entry.0.path), entry))
            .collect();
        for path in request.worktrees {
            let keep = |reason: &str| KeptWorktree {
                path: path.clone(),
                reason: reason.to_owned(),
            };
            let Some((candidate, _, kept)) = by_path.get(&canonical(Path::new(&path))).copied()
            else {
                result
                    .kept_worktrees
                    .push(keep("It isn\u{2019}t a worktree Halterio knows"));
                continue;
            };
            if let Some(reason) = kept {
                result.kept_worktrees.push(keep(reason));
                continue;
            }
            let removal = match candidate.owner {
                WorktreeOwner::Settled => {
                    let Some(chat_id) = candidate.session_id.clone() else {
                        result.kept_worktrees.push(keep("Its session is unknown"));
                        continue;
                    };
                    let size = self.size_of(&candidate.path).await;
                    crate::chat_checkout::remove(
                        self.workspace,
                        self.doc_host,
                        self.repos,
                        crate::chat_checkout::RemoveParams {
                            chat_id,
                            force: false,
                        },
                    )
                    .await
                    .map(|_| size)
                }
                WorktreeOwner::Gone => {
                    let size = self.size_of(&candidate.path).await;
                    crate::chat_checkout::remove_orphan(self.repos, &candidate.path)
                        .await
                        .map(|_| size)
                }
                WorktreeOwner::Active => {
                    result.kept_worktrees.push(keep("A session works in it"));
                    continue;
                }
                WorktreeOwner::RecentlyDeleted => {
                    result
                        .kept_worktrees
                        .push(keep("Its session is in Recently deleted"));
                    continue;
                }
                WorktreeOwner::Unknown => {
                    result.kept_worktrees.push(keep("No session here knows it"));
                    continue;
                }
            };
            match removal {
                Ok(bytes) => {
                    result.freed_bytes += bytes;
                    result.removed_worktrees.push(path);
                }
                Err(error) => {
                    tracing::info!(%path, %error, "storage: kept a worktree");
                    result
                        .kept_worktrees
                        .push(keep("It changed since it was measured"));
                }
            }
        }
        if !result.removed_worktrees.is_empty() {
            let journal_dir = self.sessions.run_journal().dir().to_path_buf();
            let _ = tokio::task::spawn_blocking(move || prune_deleted_worktrees(&journal_dir)).await;
        }
        if request.journals && plan.in_sync {
            let journal = self.sessions.run_journal();
            for id in &plan.orphan_journals {
                result.freed_bytes += journal.forget(id);
                result.removed_journals += 1;
            }
        }
        if request.upload_staging {
            let uploads = self.uploads.clone();
            result.freed_bytes +=
                tokio::task::spawn_blocking(move || uploads.sweep_abandoned_staging())
                    .await
                    .unwrap_or(0);
        }
        if request.unused_installs {
            result.freed_bytes += tokio::task::spawn_blocking(remove_unused_installs)
                .await
                .unwrap_or(0);
        }
        if request.database {
            let workspace = self.workspace.clone();
            result.freed_bytes += tokio::task::spawn_blocking(move || {
                let size =
                    |db: &Option<PathBuf>| db.as_deref().map(|db| dir_size(db).bytes).unwrap_or(0);
                let (db, _) = workspace.store_usage();
                let before = size(&db);
                workspace.reclaim_store_space();
                before.saturating_sub(size(&db))
            })
            .await
            .unwrap_or(0);
        }
        tracing::info!(
            removed_worktrees = result.removed_worktrees.len(),
            kept_worktrees = result.kept_worktrees.len(),
            removed_journals = result.removed_journals,
            freed = result.freed_bytes,
            "storage: cleaned up"
        );
        result
    }

    async fn size_of(&self, path: &Path) -> u64 {
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || dir_size(&path).bytes)
            .await
            .unwrap_or(0)
    }
}

/// The npm tools the engine runs besides the agents.
const TOOLS: [halterio_harness::npm_tools::NpmTool; 1] = [crate::simulators::hub::HUB];

/// What Halterio installed for its agents, and the part nothing runs any more.
fn measure_installs() -> (SizedPath, Cleanable) {
    use halterio_harness::unused_installs;
    let Some(folder) = unused_installs::folder() else {
        return Default::default();
    };
    let unused = unused_installs::list(&TOOLS);
    let unused = Cleanable {
        count: unused.len() as u64,
        bytes: unused.iter().map(|dir| dir_size(dir).bytes).sum(),
    };
    (sized(&folder), unused)
}

/// Returns the bytes given back.
fn remove_unused_installs() -> u64 {
    use halterio_harness::unused_installs;
    // Sized before: afterwards they're gone.
    let sizes: HashMap<PathBuf, u64> = unused_installs::list(&TOOLS)
        .into_iter()
        .map(|dir| {
            let bytes = dir_size(&dir).bytes;
            (dir, bytes)
        })
        .collect();
    unused_installs::remove(&TOOLS)
        .iter()
        .filter_map(|dir| sizes.get(dir))
        .sum()
}

/// How recently a worktree no session knows must have changed to be left
/// alone.
const FRESH: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Whether `path` itself changed within `window` (an unreadable time counts
/// as recent: keep it).
fn changed_within(path: &Path, window: std::time::Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_none_or(|age| age < window)
}

async fn current_branch(repos: &Repos, path: &Path) -> Option<String> {
    repos
        .git(&["branch", "--show-current"], Some(path))
        .await
        .ok()
        .filter(|branch| !branch.is_empty())
}

/// The journal file kinds `crate::run_journal` keeps per chat.
const JOURNAL_SUFFIXES: [&str; 4] = ["jsonl", "resume", "shutdown", "stopped"];

/// The (sanitized) chat ids with any journal file in `dir`.
fn journal_ids(dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let ext = path.extension()?.to_str()?;
            JOURNAL_SUFFIXES
                .contains(&ext)
                .then(|| path.file_stem()?.to_str().map(str::to_owned))?
        })
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

fn journal_files(dir: &Path, id: &str) -> Vec<PathBuf> {
    JOURNAL_SUFFIXES
        .iter()
        .map(|ext| dir.join(format!("{id}.{ext}")))
        .collect()
}

/// Agents' own session files under `home`, where they exist.
fn agent_files(home: &Path) -> Vec<AgentFiles> {
    [
        ("Claude Code", home.join(".claude").join("projects")),
        ("Codex", home.join(".codex").join("sessions")),
    ]
    .into_iter()
    .filter(|(_, path)| path.is_dir())
    .map(|(agent, path)| AgentFiles {
        agent: agent.into(),
        size: sized(&path),
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place<'a>(id: &'a str, settled: bool, cwd: &str) -> SessionPlace<'a> {
        SessionPlace {
            id,
            title: Some(id),
            settled,
            cwd: PathBuf::from(cwd),
        }
    }

    fn owners_of(found: &[Candidate]) -> Vec<(String, WorktreeOwner, Option<String>)> {
        found
            .iter()
            .map(|c| (c.path.display().to_string(), c.owner, c.session_id.clone()))
            .collect()
    }

    #[test]
    fn a_session_still_working_wins_and_only_worktrees_count() {
        let sessions = [
            place("settled", true, "/w/shared"),
            place("live", false, "/w/shared"),
            place("done", true, "/w/done"),
            place("project", false, "/repo"),
        ];
        let trashed = [
            ("deleted".to_string(), PathBuf::from("/w/deleted")),
            ("deleted-too".to_string(), PathBuf::from("/w/done")),
        ];
        let deleted = [
            ("purged".to_string(), PathBuf::from("/w/purged")),
            // Seen deleted once, back since: its session wins.
            ("done".to_string(), PathBuf::from("/w/done")),
        ];
        let scanned = [
            PathBuf::from("/w/done"),
            PathBuf::from("/w/deleted"),
            PathBuf::from("/w/purged"),
            PathBuf::from("/w/orphan"),
        ];
        let found = owners(
            &sessions,
            &trashed,
            &deleted,
            &scanned,
            Path::to_path_buf,
            |p| p.starts_with("/w"),
        );
        assert_eq!(
            owners_of(&found),
            [
                (
                    "/w/shared".into(),
                    WorktreeOwner::Active,
                    Some("live".into())
                ),
                (
                    "/w/done".into(),
                    WorktreeOwner::Settled,
                    Some("done".into())
                ),
                (
                    "/w/deleted".into(),
                    WorktreeOwner::RecentlyDeleted,
                    Some("deleted".into())
                ),
                (
                    "/w/purged".into(),
                    WorktreeOwner::Gone,
                    Some("purged".into())
                ),
                // Nobody here knows it: it may be another Halterio's.
                ("/w/orphan".into(), WorktreeOwner::Unknown, None),
            ]
        );
    }

    #[test]
    fn deleted_worktrees_are_recorded_once_and_pruned_when_gone() {
        let dir = tempfile::tempdir().unwrap();
        let journals = dir.path().join("journals");
        std::fs::create_dir_all(&journals).unwrap();
        assert!(deleted_worktrees(&journals).is_empty());
        let there = dir.path().join("there");
        std::fs::create_dir_all(&there).unwrap();
        let rows = [
            ("a".to_string(), there.clone()),
            ("b".to_string(), dir.path().join("not-there")),
        ];
        note_deleted_worktrees(&journals, &rows);
        note_deleted_worktrees(&journals, &rows[..1]);
        assert_eq!(deleted_worktrees(&journals), rows);
        assert!(dir.path().join(DELETED_BOOK).exists());
        prune_deleted_worktrees(&journals);
        assert_eq!(deleted_worktrees(&journals), rows[..1]);
    }

    #[test]
    fn the_same_folder_written_two_ways_is_one_worktree() {
        let sessions = [place("a", true, "/w/x/"), place("b", false, "/w/x")];
        let key = |p: &Path| PathBuf::from(p.to_string_lossy().trim_end_matches('/'));
        let found = owners(&sessions, &[], &[], &[PathBuf::from("/w/x")], key, |_| true);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].owner, WorktreeOwner::Active);
    }

    #[test]
    fn sizes_add_up_without_following_links() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), vec![0; 1000]).unwrap();
        std::fs::create_dir_all(dir.path().join("sub/deeper")).unwrap();
        std::fs::write(dir.path().join("sub/deeper/b"), vec![0; 234]).unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("big"), vec![0; 50_000]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
        let size = dir_size(dir.path());
        assert!(size.bytes >= 1234 && size.bytes < 50_000, "{size:?}");
        assert_eq!(
            dir_size(&dir.path().join("a")),
            DirSize {
                bytes: 1000,
                files: 1
            }
        );
        assert_eq!(dir_size(&dir.path().join("missing")), DirSize::default());
    }

    #[test]
    fn journal_ids_cover_every_marker_kind() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "a.jsonl",
            "a.resume",
            "b.shutdown",
            "c.stopped",
            "notes.txt",
        ] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        assert_eq!(journal_ids(dir.path()), ["a", "b", "c"]);
    }

    #[test]
    fn kept_reasons_read_as_sentences() {
        use crate::chat_checkout::{Checkout, DiffStat, Kind};
        let checkout = |dirty: bool, files: u32, unmerged: u32| Checkout {
            kind: Kind::Worktree,
            path: "/w".into(),
            branch: Some("halterio/x".into()),
            base: None,
            ahead: Some(unmerged),
            unmerged: Some(unmerged),
            dirty,
            diff_stat: DiffStat {
                files,
                insertions: 0,
                deletions: 0,
            },
        };
        assert_eq!(
            kept_reason(&checkout(true, 3, 0)),
            "It has uncommitted changes in 3 files"
        );
        assert_eq!(
            kept_reason(&checkout(false, 0, 1)),
            "1 commit isn\u{2019}t on any other branch"
        );
        assert_eq!(
            kept_reason(&checkout(true, 1, 2)),
            "It has uncommitted changes, and 2 commits aren\u{2019}t on any other branch"
        );
    }
}
