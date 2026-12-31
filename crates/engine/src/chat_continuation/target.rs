//! The computer a session goes on at (§5.2, §6): the project with the
//! commit, cloned when it isn't here, then the new session on a worktree of
//! its own.
//!
//! Both calls run as tasks of the engine. A caller that goes away in the
//! middle leaves no clone or session half made, and finds out later with
//! `existing_only`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::Utc;
use futures::StreamExt;
use halterio_doc::fork::ContinuedOrigin;
use halterio_doc::{ForkKind, ForkResume, ForkSeam, MessageRole, SessionMessageEntry};
use halterio_proto::chat_continuation::{
    ContinuationRefusal, ContinuationSourceSession, ContinuationTargetReady, MAX_HISTORY_BYTES,
    PrepareContinuationTargetRequest, StartChatContinuationRequest, StartChatContinuationResponse,
    continued_title,
};
use halterio_proto::{Chat, ChatConfig, ChatLink, HarnessId, Space, Worktree};

use super::history;
use crate::git_command::{git, run};
use crate::project_copy::{plain_relative, without_credentials};
use crate::workspace_host::linked_worktree_root;
use crate::{
    DocHost, EngineError, HarnessRegistry, ProjectActionsStore, Repos, SessionsEngine, Terminals,
    WorkspaceHost,
};

/// Longest one fetch may take. A clone has no limit here, as anywhere.
const FETCH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Projects looked at together while searching.
const LOOKUPS: usize = 8;
/// Longest a title or a computer's name from the source is kept.
const NAME_CHARS: usize = 200;

type Answer<T> = Result<T, ContinuationRefusal>;

/// What [`ContinuationTarget`] works with, all from the engine.
pub struct TargetDeps {
    pub workspace: WorkspaceHost,
    pub doc_host: DocHost,
    pub sessions: SessionsEngine,
    pub registry: Arc<HarnessRegistry>,
    pub repos: Repos,
    pub project_actions: ProjectActionsStore,
    pub terminals: Terminals,
}

#[derive(Clone)]
pub struct ContinuationTarget {
    inner: Arc<Inner>,
}

struct Inner {
    deps: TargetDeps,
    /// One preparation per repository: two calls would clone it twice.
    origins: Locks,
    /// One start or question per new session.
    starts: Locks,
    /// Ids someone was told don't exist: the attempt was dropped, so its
    /// start must not succeed later.
    dropped: Mutex<HashSet<String>>,
}

/// A lock per key, for as long as someone holds or waits for it.
#[derive(Default)]
struct Locks(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

impl Locks {
    async fn hold(&self, key: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let one = {
            let mut locks = lock(&self.0);
            locks.retain(|_, one| Arc::strong_count(one) > 1);
            locks.entry(key.to_owned()).or_default().clone()
        };
        one.lock_owned().await
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One of this computer's projects, in a checkout of the wanted repository.
struct Found {
    space: Space,
    top: PathBuf,
    /// The project's folder below `top`, with forward slashes.
    subfolder: String,
}

impl ContinuationTarget {
    pub fn new(deps: TargetDeps) -> Self {
        Self {
            inner: Arc::new(Inner {
                deps,
                origins: Locks::default(),
                starts: Locks::default(),
                dropped: Mutex::default(),
            }),
        }
    }

    /// `PrepareContinuationTarget`: a project of this computer whose
    /// repository has the commit. A project that isn't here is cloned.
    pub async fn prepare(
        &self,
        request: PrepareContinuationTargetRequest,
    ) -> Answer<ContinuationTargetReady> {
        let inner = self.inner.clone();
        let done = tokio::spawn(async move { inner.prepare(request).await });
        self.answer(done.await)
    }

    /// `StartChatContinuation`: the new session, on a new worktree at the
    /// commit. The same id again answers with the session it made.
    pub async fn start(
        &self,
        request: StartChatContinuationRequest,
    ) -> Answer<StartChatContinuationResponse> {
        let inner = self.inner.clone();
        let done = tokio::spawn(async move { inner.start(request).await });
        self.answer(done.await)
    }

    fn answer<T>(&self, done: Result<Answer<T>, tokio::task::JoinError>) -> Answer<T> {
        let answer = done.unwrap_or_else(|error| Err(self.inner.start_failed(&error.to_string())));
        if let Err(refusal) = &answer {
            tracing::info!(code = ?refusal.code, message = %refusal.message, "a session can’t go on here");
        }
        answer
    }
}

impl Inner {
    fn name(&self) -> String {
        let devices = self.deps.workspace.read_devices().unwrap_or_default();
        devices
            .into_iter()
            .find(|device| device.id == self.deps.doc_host.device_id())
            .map(|device| device.name)
            .unwrap_or_default()
    }

    fn start_failed(&self, raw: &str) -> ContinuationRefusal {
        ContinuationRefusal::start_failed(&self.name(), raw)
    }

    fn failed(&self, error: impl std::fmt::Display) -> ContinuationRefusal {
        self.start_failed(&error.to_string())
    }

    // ── the project ─────────────────────────────────────────────────────

    async fn prepare(
        &self,
        request: PrepareContinuationTargetRequest,
    ) -> Answer<ContinuationTargetReady> {
        let url = without_credentials(request.origin_url.trim());
        if url.is_empty() || url.starts_with('-') {
            return Err(self.start_failed("the project’s origin isn’t a repository address"));
        }
        if !is_commit(&request.commit) {
            return Err(self.start_failed("that isn’t a commit id"));
        }
        let subfolder = request.subfolder.as_deref().unwrap_or_default();
        self.check_subfolder(subfolder)?;
        // Only as text that can be a repository's name.
        let github = request
            .github_repo
            .filter(|repo| halterio_proto::cloud_chats::github_clone_url(repo).is_some());
        let key = github.as_ref().map_or_else(
            || crate::repos::remote_key(&url),
            |repo| format!("github.com/{}", repo.to_ascii_lowercase()),
        );
        let _one = self.origins.hold(&key).await;

        let (space, top) = match self.find(&url, github.as_deref(), subfolder).await? {
            Some(found) => (found.space, repository_of(&found.top)),
            None => self.clone(&url, github.as_deref(), subfolder).await?,
        };
        self.prove_commit(&top, &request.commit, github.as_deref())
            .await?;
        Ok(ContinuationTargetReady {
            space_id: space.id,
            repo_path: top.to_string_lossy().into_owned(),
        })
    }

    fn check_subfolder(&self, subfolder: &str) -> Answer<()> {
        // Forward slashes on the wire: with one of the other kind it isn't a
        // path git gave.
        if !subfolder.is_empty() && (subfolder.contains('\\') || plain_relative(subfolder).is_err())
        {
            return Err(self.start_failed("the session’s folder isn’t inside its repository"));
        }
        Ok(())
    }

    fn own_spaces(&self) -> Answer<Vec<Space>> {
        let device = self.deps.doc_host.device_id();
        let spaces = self.deps.workspace.read_spaces();
        let mut spaces = spaces.map_err(|error| self.failed(error))?;
        spaces.retain(|space| space.device_id == device);
        Ok(spaces)
    }

    /// The project to continue in: the same subfolder first, then one the
    /// subfolder is in, then a main checkout before a linked worktree, then
    /// the oldest.
    async fn find(
        &self,
        url: &str,
        github: Option<&str>,
        subfolder: &str,
    ) -> Answer<Option<Found>> {
        let looked: Vec<Option<Found>> = futures::stream::iter(self.own_spaces()?)
            .map(|space| look_at(space, url, github))
            .buffered(LOOKUPS)
            .collect()
            .await;
        Ok(looked.into_iter().flatten().min_by_key(|found| {
            (
                found.subfolder != subfolder,
                !Path::new(subfolder).starts_with(&found.subfolder),
                linked_worktree_root(&found.top).is_some(),
                found.space.created_at,
            )
        }))
    }

    /// Clone into Halterio's own folder and add the project.
    async fn clone(
        &self,
        url: &str,
        github: Option<&str>,
        subfolder: &str,
    ) -> Answer<(Space, PathBuf)> {
        let from = clone_url(url, github);
        let no_access = self.renew_access(github).await;
        let cloned = self.deps.repos.clone_repo_from_elsewhere(&from).await;
        let repo = cloned.map_err(|error| {
            let raw = match no_access {
                Some(reason) => format!("no GitHub access: {reason}"),
                None => error.to_string(),
            };
            ContinuationRefusal::clone_failed(&self.name(), &raw)
        })?;
        // As git spells it, as for a project that was here.
        let top = place_of(Path::new(&repo.path)).await;
        let top = top.map_or_else(|| PathBuf::from(&repo.path), |(top, _)| top);
        // The branch the clone is on may not have the session's folder.
        let folder = inside(&top, subfolder);
        let folder = if folder.is_dir() { folder } else { top.clone() };
        let path = folder.to_string_lossy().into_owned();
        let device = self.deps.doc_host.device_id();
        self.deps
            .workspace
            .create_space(&crate::new_id(), device, &path, None, true)
            .map_err(|error| self.failed(error))?;
        let space = self
            .own_spaces()?
            .into_iter()
            .find(|space| space.path == path)
            .ok_or_else(|| self.start_failed("the cloned project couldn’t be added"))?;
        Ok((space, top))
    }

    /// A Cloud computer's GitHub access lasts an hour. Nothing elsewhere.
    /// The reason when there is none; git may still get through without.
    async fn renew_access(&self, github: Option<&str>) -> Option<String> {
        let access = self.deps.registry.github_access(github?).await;
        let reason = access.and_then(Result::err)?;
        tracing::debug!(%reason, "asking origin without fresh GitHub access");
        Some(reason)
    }

    /// The commit is here, after a fetch if need be. Whether it is decides,
    /// not whether git was happy: a fetch can fail on something else.
    async fn prove_commit(&self, top: &Path, commit: &str, github: Option<&str>) -> Answer<()> {
        let mut failure = None;
        for wanted in [None, Some(commit)] {
            if has_commit(top, commit).await {
                return Ok(());
            }
            self.renew_access(github).await;
            let mut args = vec!["fetch", "--quiet", "origin"];
            args.extend(wanted);
            let fetched = run("git", top, &args, None, FETCH_TIMEOUT).await;
            let raw = match fetched {
                Ok(output) if output.success => None,
                Ok(output) => Some(output.stderr),
                Err(error) => Some(error.to_string()),
            };
            // That origin won't hand out the commit alone only means it
            // isn't there.
            if wanted.is_none() {
                failure = raw;
            }
        }
        if has_commit(top, commit).await {
            return Ok(());
        }
        Err(match failure {
            Some(raw) => ContinuationRefusal::fetch_failed(&self.name(), &raw),
            None => ContinuationRefusal::commit_not_found(&self.name(), commit),
        })
    }

    // ── the session ─────────────────────────────────────────────────────

    async fn start(
        &self,
        request: StartChatContinuationRequest,
    ) -> Answer<StartChatContinuationResponse> {
        // It names files, and it is this session's alone.
        if uuid::Uuid::parse_str(&request.chat_id).is_err() {
            return Err(self.start_failed("the new session’s id isn’t one"));
        }
        let _one = self.starts.hold(&request.chat_id).await;
        if let Some(chat) = self.existing(&request)? {
            return Ok(StartChatContinuationResponse { chat: Some(chat) });
        }
        if request.existing_only {
            lock(&self.dropped).insert(request.chat_id);
            return Ok(StartChatContinuationResponse { chat: None });
        }
        if lock(&self.dropped).contains(&request.chat_id)
            || self.deps.workspace.chat_was_deleted(&request.chat_id)
            || self.deps.workspace.is_trashed(&request.chat_id)
        {
            return Err(self.start_failed("this attempt was given up or its session deleted"));
        }
        let entries = self.entries(&request)?;
        let (space, top) = self.checkout(&request).await?;

        let worktree = self
            .deps
            .repos
            .create_worktree_at(&top, &request.commit)
            .await
            .map_err(|error| {
                ContinuationRefusal::worktree_failed(
                    &request.commit,
                    &self.name(),
                    &error.to_string(),
                )
            })?;
        // Its report is for whoever asked for the worktree itself.
        self.deps
            .repos
            .take_worktree_include_report(Path::new(&worktree.path));
        let chat = match self.make(&request, &space, &worktree, entries) {
            Ok(chat) => chat,
            Err(error) => {
                self.deps.repos.discard_unused_worktree(&worktree).await;
                return Err(self.failed(error));
            }
        };
        self.set_up(&chat, &space, &worktree).await;
        tracing::info!(chat = %chat.id, from = %request.from.chat_id, commit = %request.commit, "session continues here");
        Ok(StartChatContinuationResponse { chat: Some(chat) })
    }

    /// The session this id already made here.
    fn existing(&self, request: &StartChatContinuationRequest) -> Answer<Option<Chat>> {
        let chat = self.deps.workspace.chat(&request.chat_id);
        let Some(chat) = chat.map_err(|error| self.failed(error))? else {
            return Ok(None);
        };
        let continues = chat
            .continued_from
            .as_ref()
            .is_some_and(|from| from.chat_id == request.from.chat_id);
        if chat.device_id != self.deps.doc_host.device_id() || !continues {
            return Err(self.start_failed("another session has this one’s id"));
        }
        Ok(Some(chat))
    }

    /// The conversation, read strictly: what this build doesn't know would
    /// be lost without a word.
    fn entries(&self, request: &StartChatContinuationRequest) -> Answer<Vec<SessionMessageEntry>> {
        if history::json_len(&request.entries) > MAX_HISTORY_BYTES {
            return Err(self.start_failed("the conversation is too long to copy"));
        }
        // The seam's own id can't be one of them either.
        let mut ids = HashSet::from([seam_id(&request.chat_id)]);
        let mut entries = Vec::with_capacity(request.entries.len());
        for entry in &request.entries {
            let entry: SessionMessageEntry =
                serde_json::from_value(entry.clone()).map_err(|error| {
                    tracing::warn!(%error, "an entry of a continued session isn’t known here");
                    self.start_failed(
                        "the conversation has something this Halterio doesn’t know. Update it, then try again",
                    )
                })?;
            if entry.id.is_empty() || !ids.insert(entry.id.clone()) {
                return Err(self.start_failed("the conversation has the same message twice"));
            }
            entries.extend(history::portable(entry));
        }
        if !entries.iter().any(|entry| entry.role == MessageRole::User) {
            return Err(self.start_failed("the conversation has no message in it"));
        }
        Ok(entries)
    }

    /// The project and its repository's top folder, with the commit and the
    /// session's folder in it.
    async fn checkout(&self, request: &StartChatContinuationRequest) -> Answer<(Space, PathBuf)> {
        if !is_commit(&request.commit) {
            return Err(self.start_failed("that isn’t a commit id"));
        }
        let subfolder = request.subfolder.as_deref().unwrap_or_default();
        self.check_subfolder(subfolder)?;
        let space = self
            .own_spaces()?
            .into_iter()
            .find(|space| space.id == request.space_id)
            .ok_or_else(|| self.start_failed("its project is no longer there"))?;
        let Some((top, _)) = place_of(Path::new(&space.path)).await else {
            return Err(self.start_failed("its project’s folder is no longer there"));
        };
        let top = repository_of(&top);
        if !has_commit(&top, &request.commit).await {
            return Err(ContinuationRefusal::commit_not_found(
                &self.name(),
                &request.commit,
            ));
        }
        if !subfolder.is_empty() {
            let folder = format!("{}:{subfolder}", request.commit);
            let kind = git(&top, &["cat-file", "-t", &folder]).await;
            if !kind.is_ok_and(|kind| kind.stdout.trim() == "tree") {
                return Err(self.start_failed("the session’s folder isn’t in that commit"));
            }
        }
        Ok((space, top))
    }

    /// The transcript, durable first, then the row that shows it.
    fn make(
        &self,
        request: &StartChatContinuationRequest,
        space: &Space,
        worktree: &Worktree,
        entries: Vec<SessionMessageEntry>,
    ) -> Result<Chat, EngineError> {
        let deps = &self.deps;
        let cwd = inside(
            Path::new(&worktree.path),
            request.subfolder.as_deref().unwrap_or_default(),
        );
        // A sparse checkout can leave it out.
        if !cwd.is_dir() {
            return Err(EngineError::Other(
                "the session’s folder isn’t in the new worktree".into(),
            ));
        }
        let cwd = cwd.to_string_lossy().into_owned();
        let from = ContinuationSourceSession {
            device_name: clipped(&request.from.device_name),
            title: clipped(&request.from.title),
            ..request.from.clone()
        };
        let config = request.config.clone().map(|config| ChatConfig {
            // It names a sign-in on the source.
            account: None,
            ..config
        });
        let harness = config
            .as_ref()
            .map_or(HarnessId::ClaudeCode, |config| config.harness);

        let doc = deps.doc_host.open(&request.chat_id)?;
        // Without a row it is from a start that stopped halfway.
        if let Some(first) = doc.doc().read_entries()?.first() {
            doc.doc().truncate_from(&first.id)?;
        }
        crate::chat_fork::copy_entries(doc.doc(), &entries)?;
        doc.doc().push_message(&crate::chat_fork::seam_message(
            seam_id(&request.chat_id),
            &from.chat_id,
            from.title.clone(),
            ForkSeam {
                kind: ForkKind::Continued,
                message_id: None,
                resume: ForkResume::Summary,
                harness: Some(harness.as_str().to_owned()),
                origin: Some(ContinuedOrigin {
                    device_id: from.device_id.clone(),
                    device_name: from.device_name.clone(),
                    root: from.root,
                    cwd: from.cwd,
                    branch: from.branch,
                    commit: request.commit.clone(),
                    omitted: from.omitted,
                }),
                note: None,
            },
            deps.doc_host.device_id(),
        ))?;
        doc.doc().mark_history_owed()?;
        deps.doc_host.persist_fork(&doc)?;

        if let Some(level) = request.held_at {
            deps.sessions.enforcement().hold(&request.chat_id, level);
        }
        let now = Utc::now();
        let chat = Chat {
            id: request.chat_id.clone(),
            device_id: deps.doc_host.device_id().to_owned(),
            title: Some(continued_title(&clipped(&request.title))),
            archived: false,
            cwd: Some(cwd.clone()),
            branch: Some(worktree.branch.clone()),
            checkout_id: worktree.checkout_id.clone(),
            source_context: None,
            config,
            last_message_preview: None,
            last_message_at: None,
            created_at: now,
            harness_session_id: None,
            harness_session_cwd: None,
            harness_session_harness: None,
            space_id: Some(space.id.clone()),
            // The person made it: it isn't news.
            last_seen_at: Some(now),
            room_gen: Some(2),
            parent_chat_id: None,
            continued_from: Some(ChatLink {
                chat_id: from.chat_id,
                device_id: from.device_id,
                device_name: from.device_name,
                title: from.title,
                at: now,
                dismissed_at: None,
            }),
            continued_to: None,
        };
        // This engine gave it both, as `createChat` notes them.
        deps.workspace.note_chat_folder(&chat.id, &cwd);
        if let Some(config) = &chat.config {
            deps.workspace.note_chat_level(&chat.id, config.sandbox);
        }
        deps.workspace.import_chat_row(&chat)?;
        // The answer makes the original point here: not before it is kept.
        deps.workspace.flush();
        Ok(deps.workspace.chat(&chat.id)?.unwrap_or(chat))
    }

    /// The project's setup Action, in the project's folder of the worktree.
    /// The session stands when it fails.
    async fn set_up(&self, chat: &Chat, space: &Space, worktree: &Worktree) {
        let project = Path::new(&space.path);
        let Some((_, subfolder)) = place_of(project).await else {
            return;
        };
        let Ok(project_root) = std::fs::canonicalize(project) else {
            return;
        };
        let root = Path::new(&worktree.path);
        let folder = inside(root, &subfolder);
        let folder = if folder.is_dir() {
            folder
        } else {
            root.to_path_buf()
        };
        let started = crate::project_actions::start_worktree_setup(
            &self.deps.project_actions,
            &self.deps.terminals,
            space,
            &project_root,
            &folder,
        );
        if let Ok(Some(run)) = started {
            let _ = self
                .deps
                .terminals
                .associate_chat(&run.terminal.id, &chat.id);
        }
    }
}

fn seam_id(chat_id: &str) -> String {
    format!("fork:{chat_id}")
}

/// A full object id, never a name or an option.
fn is_commit(commit: &str) -> bool {
    matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

fn clipped(text: &str) -> String {
    halterio_doc::clip_brief_text(text, NAME_CHARS)
}

/// `subfolder` (forward slashes) below `root`, spelled as this system does.
fn inside(root: &Path, subfolder: &str) -> PathBuf {
    subfolder
        .split('/')
        .filter(|name| !name.is_empty())
        .fold(root.to_path_buf(), |path, name| path.join(name))
}

/// Where to clone from. The source's SSH alias may not exist here.
fn clone_url(url: &str, github: Option<&str>) -> String {
    let on_github = crate::source_control::parse_git_remote(url)
        .is_some_and(|remote| remote.host.eq_ignore_ascii_case("github.com"));
    match github {
        Some(repo) if !on_github => format!("git@github.com:{repo}.git"),
        _ => url.to_owned(),
    }
}

/// The checkout `folder` is in, and where in it.
async fn place_of(folder: &Path) -> Option<(PathBuf, String)> {
    if !folder.is_dir() {
        return None;
    }
    let top = git(folder, &["rev-parse", "--show-toplevel"]).await.ok()?;
    let below = git(folder, &["rev-parse", "--show-prefix"]).await.ok()?;
    let top_line = top.stdout.trim_end_matches(['\n', '\r']);
    let below_line = below.stdout.trim_end_matches(['\n', '\r', '/']);
    (top.success && below.success && !top_line.is_empty())
        .then(|| (PathBuf::from(top_line), below_line.to_owned()))
}

/// The main checkout of the one at `top`: a linked worktree can go away.
fn repository_of(top: &Path) -> PathBuf {
    linked_worktree_root(top)
        .map(PathBuf::from)
        .filter(|root| root.is_dir())
        .unwrap_or_else(|| top.to_path_buf())
}

/// `space`, when its checkout is one of the wanted repository.
async fn look_at(space: Space, url: &str, github: Option<&str>) -> Option<Found> {
    let (top, subfolder) = place_of(Path::new(&space.path)).await?;
    let origin = git(&top, &["remote", "get-url", "origin"]).await.ok()?;
    let origin = origin.stdout.trim();
    if origin.is_empty() {
        return None;
    }
    let same = crate::repos::same_remote(origin, url)
        || match github {
            Some(repo) => crate::source_control::github_repository(origin)
                .await
                .is_some_and(|here| here.eq_ignore_ascii_case(repo)),
            None => false,
        };
    same.then_some(Found {
        space,
        top,
        subfolder,
    })
}

async fn has_commit(top: &Path, commit: &str) -> bool {
    let wanted = format!("{commit}^{{commit}}");
    git(top, &["rev-parse", "--verify", "--quiet", &wanted])
        .await
        .is_ok_and(|found| found.success)
}

#[cfg(test)]
#[path = "target_tests.rs"]
mod tests;
