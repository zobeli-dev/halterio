//! Git and pull request triggers (automations.md §4.2), and the watcher
//! registry that also runs the Linear poller and folder watches
//! ([`super::folder`]).
//!
//! - **Git**: one shared `fs_watch` registration on a repository's git
//!   directory, plus a slow repair poll. A change re-reads the refs and
//!   diffs them against the last snapshot: `branch_updated` for local and
//!   remote-tracking refs, `tag_created` for new tags. An optional
//!   background `git fetch` makes remote pushes visible.
//! - **Pull requests**: one `gh` poller per GitHub repository, alive only
//!   while an enabled automation watches it. Each poll reads the open and
//!   recently merged PRs in one GraphQL request and diffs them against the
//!   previous poll.
//!
//! Both persist their last snapshot, so a restart neither fires for old
//! state nor loses what changed while the engine was down. The service
//! matches events to automations, applies filters, coalesces and
//! de-duplicates them.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use halterio_proto::automations::{GitEvent, PrEvent};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::sync::mpsc;

use super::proc;
use crate::fs_watch::FsWatchHub;

/// The poll interval when none is set, and its floor.
pub(crate) const DEFAULT_PR_INTERVAL: Duration = Duration::from_secs(3 * 60);
const MIN_PR_INTERVAL: Duration = Duration::from_secs(60);
/// Events for one PR within this window become one run.
pub(crate) const DEFAULT_COALESCE: Duration = Duration::from_secs(120);
/// Ref changes settle this long before the refs are read.
const GIT_DEBOUNCE: Duration = Duration::from_secs(2);
/// The repair poll for a watch that failed or missed something.
const GIT_REPAIR_POLL: Duration = Duration::from_secs(60);
const OPEN_PRS: usize = 40;
const MERGED_PRS: usize = 10;

// ---- pull requests --------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PullRequest {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub author: String,
    pub author_association: String,
    pub base: String,
    pub head: String,
    pub head_sha: String,
    pub labels: Vec<String>,
    pub draft: bool,
    pub merged: bool,
    #[serde(default)]
    pub open: bool,
    #[serde(default)]
    pub merge_sha: Option<String>,
    #[serde(default)]
    pub review_requests: Vec<String>,
    #[serde(default)]
    pub reviews: Vec<Comment>,
    /// Conversation comments.
    #[serde(default)]
    pub comments: Vec<Comment>,
    /// Inline review-thread comments.
    #[serde(default)]
    pub review_comments: Vec<Comment>,
    #[serde(default)]
    pub ci: Option<Ci>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Comment {
    pub id: String,
    pub author: String,
    pub association: String,
    pub body: String,
    /// Reviews: `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`.
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum CiState {
    Pending,
    Failed,
    Passed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Ci {
    pub head_sha: String,
    pub state: CiState,
    /// The failing (or newest) check suite: the event id.
    pub suite_id: String,
    #[serde(default)]
    pub failing: Vec<String>,
}

/// One thing that happened to a PR.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PrHit {
    pub event: PrEvent,
    /// Unique per automation: `pr:<n>:<event>:<id>`.
    pub event_id: String,
    /// Who caused it (comments and reviews).
    pub actor: Option<String>,
    pub actor_association: Option<String>,
    /// Untrusted text that comes with it (a comment body).
    pub text: Option<String>,
    /// Plain words: "pushed abc1234", "CI failed (lint, test)".
    pub detail: String,
}

/// What changed between two polls of one PR. `prev` is `None` for a PR the
/// previous poll didn't see.
pub(crate) fn pr_hits(
    prev: Option<&PullRequest>,
    cur: &PullRequest,
    me: Option<&str>,
) -> Vec<PrHit> {
    let n = cur.number;
    let mut hits = Vec::new();
    let mut hit = |event: PrEvent, id: &str, detail: String| {
        hits.push(PrHit {
            event,
            event_id: format!("pr:{n}:{}:{id}", event_key(event)),
            actor: None,
            actor_association: None,
            text: None,
            detail,
        });
    };
    let mine = |author: &str| me.is_some_and(|me| me.eq_ignore_ascii_case(author));
    match prev {
        None => {
            if cur.open && !cur.draft {
                hit(PrEvent::Opened, "opened", "opened".into());
            }
            if cur.merged {
                let sha = cur.merge_sha.clone().unwrap_or_default();
                hit(PrEvent::Merged, &sha, "merged".into());
            }
            return hits;
        }
        Some(prev) => {
            if cur.open && !cur.draft && prev.draft {
                hit(PrEvent::Opened, "ready", "marked ready for review".into());
            }
            if cur.open && prev.head_sha != cur.head_sha && !cur.head_sha.is_empty() {
                hit(
                    PrEvent::Pushed,
                    &cur.head_sha,
                    format!("pushed {}", short_sha(&cur.head_sha)),
                );
            }
            if cur.merged && !prev.merged {
                let sha = cur.merge_sha.clone().unwrap_or_default();
                hit(PrEvent::Merged, &sha, "merged".into());
            }
            for label in cur.labels.iter().filter(|l| !prev.labels.contains(l)) {
                hit(PrEvent::LabelAdded, label, format!("labeled {label}"));
            }
            for reviewer in cur
                .review_requests
                .iter()
                .filter(|r| !prev.review_requests.contains(r))
            {
                hit(
                    PrEvent::ReviewRequested,
                    reviewer,
                    format!("review requested from {reviewer}"),
                );
            }
            if cur.open
                && let Some(ci) = &cur.ci
                && ci.state != CiState::Pending
                && prev
                    .ci
                    .as_ref()
                    .is_none_or(|p| p.head_sha != ci.head_sha || p.state != ci.state)
            {
                let (event, detail) = match ci.state {
                    CiState::Failed if ci.failing.is_empty() => {
                        (PrEvent::CiFailed, "CI failed".to_string())
                    }
                    CiState::Failed => (
                        PrEvent::CiFailed,
                        format!("CI failed ({})", ci.failing.join(", ")),
                    ),
                    _ => (PrEvent::CiPassed, "CI passed".to_string()),
                };
                hit(
                    event,
                    &format!("{}:{}", short_sha(&ci.head_sha), ci.suite_id),
                    detail,
                );
            }
        }
    }
    let prev = prev.expect("handled above");
    let seen = |list: &[Comment], id: &str| list.iter().any(|c| c.id == id);
    let mut push_comment = |event: PrEvent, c: &Comment, detail: String| {
        hits.push(PrHit {
            event,
            event_id: format!("pr:{n}:{}:{}", event_key(event), c.id),
            actor: Some(c.author.clone()),
            actor_association: Some(c.association.clone()),
            text: Some(c.body.clone()),
            detail,
        });
    };
    for review in cur.reviews.iter().filter(|r| !seen(&prev.reviews, &r.id)) {
        // An automation acting as you must not trigger itself.
        if !mine(&review.author) {
            let state = review
                .state
                .as_deref()
                .unwrap_or("COMMENTED")
                .to_lowercase();
            push_comment(
                PrEvent::ReviewSubmitted,
                review,
                format!("{} reviewed ({})", review.author, state.replace('_', " ")),
            );
        }
    }
    for comment in cur
        .comments
        .iter()
        .chain(cur.review_comments.iter())
        .filter(|c| !seen(&prev.comments, &c.id) && !seen(&prev.review_comments, &c.id))
    {
        // Every new comment is a command candidate; the service checks the prefix.
        push_comment(
            PrEvent::CommentCommand,
            comment,
            format!("{} commented", comment.author),
        );
        if !mine(&comment.author) {
            push_comment(
                PrEvent::ReviewComment,
                comment,
                format!("{} commented", comment.author),
            );
        }
    }
    hits
}

fn event_key(event: PrEvent) -> &'static str {
    match event {
        PrEvent::Opened => "opened",
        PrEvent::Pushed => "pushed",
        PrEvent::Merged => "merged",
        PrEvent::LabelAdded => "label",
        PrEvent::ReviewRequested => "review_requested",
        PrEvent::ReviewSubmitted => "review",
        PrEvent::ReviewComment => "comment",
        PrEvent::CiFailed => "ci_failed",
        PrEvent::CiPassed => "ci_passed",
        PrEvent::CommentCommand => "command",
    }
}

pub(crate) fn short_sha(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

const PR_FIELDS: &str = "number title body url isDraft merged state
  mergeCommit { oid }
  authorAssociation author { login }
  baseRefName headRefName headRefOid
  labels(first: 30) { nodes { name } }
  reviewRequests(first: 20) { nodes { requestedReviewer { ... on User { login } ... on Team { slug } } } }
  reviews(last: 20) { nodes { id author { login } authorAssociation state body } }
  comments(last: 30) { nodes { id author { login } authorAssociation body } }
  reviewThreads(last: 20) { nodes { comments(last: 10) { nodes { id author { login } authorAssociation body } } } }
  commits(last: 1) { nodes { commit { oid checkSuites(first: 30) { nodes { databaseId status conclusion app { slug } } } } } }";

fn pr_query() -> String {
    format!(
        "query($owner: String!, $name: String!) {{ repository(owner: $owner, name: $name) {{
           open: pullRequests(first: {OPEN_PRS}, states: [OPEN], orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ nodes {{ {PR_FIELDS} }} }}
           merged: pullRequests(first: {MERGED_PRS}, states: [MERGED], orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ nodes {{ {PR_FIELDS} }} }}
         }} }}"
    )
}

/// Parse the GraphQL reply into PRs keyed by number.
pub(crate) fn parse_prs(reply: &serde_json::Value) -> Result<BTreeMap<u64, PullRequest>, String> {
    if let Some(errors) = reply.get("errors").and_then(|e| e.as_array())
        && let Some(first) = errors.first()
    {
        return Err(first["message"]
            .as_str()
            .unwrap_or("GitHub error")
            .to_string());
    }
    let repo = &reply["data"]["repository"];
    if repo.is_null() {
        return Err("repository not found".into());
    }
    let mut out = BTreeMap::new();
    for key in ["open", "merged"] {
        for node in repo[key]["nodes"].as_array().into_iter().flatten() {
            if let Some(pr) = parse_pr(node) {
                out.insert(pr.number, pr);
            }
        }
    }
    Ok(out)
}

fn parse_pr(node: &serde_json::Value) -> Option<PullRequest> {
    let s = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let comment = |c: &serde_json::Value| Comment {
        id: s(&c["id"]),
        author: s(&c["author"]["login"]),
        association: s(&c["authorAssociation"]),
        body: s(&c["body"]),
        state: c["state"].as_str().map(str::to_string),
    };
    let nodes = |v: &serde_json::Value| v["nodes"].as_array().cloned().unwrap_or_default();
    let commit = nodes(&node["commits"]).first().map(|c| c["commit"].clone());
    let ci = commit.as_ref().and_then(|commit| {
        let suites = nodes(&commit["checkSuites"]);
        if suites.is_empty() {
            return None;
        }
        let mut failing = Vec::new();
        let mut failing_ids = Vec::new();
        let mut pending = false;
        let mut newest = 0i64;
        for suite in &suites {
            let id = suite["databaseId"].as_i64().unwrap_or_default();
            newest = newest.max(id);
            let status = suite["status"].as_str().unwrap_or_default();
            let conclusion = suite["conclusion"].as_str().unwrap_or_default();
            if status != "COMPLETED" {
                // Queued suites without runs (apps that never report) don't hold CI pending.
                if status != "QUEUED" {
                    pending = true;
                }
                continue;
            }
            if matches!(
                conclusion,
                "FAILURE" | "TIMED_OUT" | "CANCELLED" | "STARTUP_FAILURE" | "ACTION_REQUIRED"
            ) {
                failing.push(s(&suite["app"]["slug"]));
                failing_ids.push(id);
            }
        }
        let state = if !failing.is_empty() && !pending {
            CiState::Failed
        } else if pending {
            CiState::Pending
        } else {
            CiState::Passed
        };
        failing.sort();
        failing.dedup();
        failing_ids.sort_unstable();
        Some(Ci {
            head_sha: s(&commit["oid"]),
            state,
            suite_id: failing_ids.first().copied().unwrap_or(newest).to_string(),
            failing,
        })
    });
    let mut review_requests: Vec<String> = nodes(&node["reviewRequests"])
        .iter()
        .filter_map(|r| {
            let reviewer = &r["requestedReviewer"];
            reviewer["login"]
                .as_str()
                .or_else(|| reviewer["slug"].as_str())
                .map(str::to_string)
        })
        .collect();
    review_requests.sort();
    Some(PullRequest {
        number: node["number"].as_u64()?,
        title: s(&node["title"]),
        body: s(&node["body"]),
        url: s(&node["url"]),
        author: s(&node["author"]["login"]),
        author_association: s(&node["authorAssociation"]),
        base: s(&node["baseRefName"]),
        head: s(&node["headRefName"]),
        head_sha: s(&node["headRefOid"]),
        labels: nodes(&node["labels"])
            .iter()
            .map(|l| s(&l["name"]))
            .collect(),
        draft: node["isDraft"].as_bool().unwrap_or(false),
        merged: node["merged"].as_bool().unwrap_or(false),
        open: node["state"].as_str() == Some("OPEN"),
        merge_sha: node["mergeCommit"]["oid"].as_str().map(str::to_string),
        review_requests,
        reviews: nodes(&node["reviews"]).iter().map(comment).collect(),
        comments: nodes(&node["comments"]).iter().map(comment).collect(),
        review_comments: nodes(&node["reviewThreads"])
            .iter()
            .flat_map(|t| nodes(&t["comments"]))
            .map(|c| comment(&c))
            .collect(),
        ci,
    })
}

/// `owner/name` → (owner, name).
fn split_repo(repo: &str) -> Option<(&str, &str)> {
    let (owner, name) = repo.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/')).then_some((owner, name))
}

/// Read a repository's open and recently merged PRs.
pub(crate) async fn fetch_prs(repo: &str) -> Result<BTreeMap<u64, PullRequest>, String> {
    let (owner, name) = split_repo(repo).ok_or_else(|| format!("{repo:?} is not owner/name"))?;
    let query = pr_query();
    let out = proc::run(
        "gh",
        &[
            "api",
            "graphql",
            "-f",
            &format!("query={query}"),
            "-F",
            &format!("owner={owner}"),
            "-F",
            &format!("name={name}"),
        ],
        None,
        Duration::from_secs(60),
    )
    .await?;
    let reply: serde_json::Value =
        serde_json::from_str(&out).map_err(|e| format!("unreadable gh reply: {e}"))?;
    parse_prs(&reply)
}

/// The signed-in `gh` user (`@me` in filters).
pub(crate) async fn gh_login() -> Option<String> {
    proc::run(
        "gh",
        &["api", "user", "--jq", ".login"],
        None,
        Duration::from_secs(20),
    )
    .await
    .ok()
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty())
}

/// The GitHub `owner/name` of the repository at `path`.
pub(crate) async fn github_repo_of(path: &Path) -> Option<String> {
    proc::run(
        "gh",
        &[
            "repo",
            "view",
            "--json",
            "nameWithOwner",
            "--jq",
            ".nameWithOwner",
        ],
        Some(path),
        Duration::from_secs(20),
    )
    .await
    .ok()
    .map(|s| s.trim().to_string())
    .filter(|s| split_repo(s).is_some())
}

// ---- git -------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefKind {
    Local,
    Remote,
    Tag,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GitHit {
    pub event: GitEvent,
    pub kind: RefKind,
    /// Full ref (`refs/heads/main`).
    pub refname: String,
    /// What patterns match: `main`, `origin/main`, `v1.0`.
    pub name: String,
    pub sha: String,
}

/// `refname → sha` for heads, remotes and tags.
pub(crate) type RefSnapshot = BTreeMap<String, String>;

pub(crate) fn parse_refs(text: &str) -> RefSnapshot {
    text.lines()
        .filter_map(|line| {
            let (refname, sha) = line.split_once(' ')?;
            (!refname.ends_with("/HEAD")).then(|| (refname.to_string(), sha.trim().to_string()))
        })
        .collect()
}

pub(crate) fn git_hits(prev: &RefSnapshot, cur: &RefSnapshot) -> Vec<GitHit> {
    let mut hits = Vec::new();
    for (refname, sha) in cur {
        if prev.get(refname) == Some(sha) {
            continue;
        }
        let (event, kind, name) = if let Some(name) = refname.strip_prefix("refs/heads/") {
            (GitEvent::BranchUpdated, RefKind::Local, name)
        } else if let Some(name) = refname.strip_prefix("refs/remotes/") {
            (GitEvent::BranchUpdated, RefKind::Remote, name)
        } else if let Some(name) = refname.strip_prefix("refs/tags/") {
            // A moved tag is not a new one.
            if prev.contains_key(refname) {
                continue;
            }
            (GitEvent::TagCreated, RefKind::Tag, name)
        } else {
            continue;
        };
        hits.push(GitHit {
            event,
            kind,
            refname: refname.clone(),
            name: name.to_string(),
            sha: sha.clone(),
        });
    }
    hits
}

async fn read_refs(repo: &Path) -> Result<RefSnapshot, String> {
    proc::run(
        "git",
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
        Some(repo),
        Duration::from_secs(30),
    )
    .await
    .map(|out| parse_refs(&out))
}

async fn git_common_dir(repo: &Path) -> Option<PathBuf> {
    let out = proc::run(
        "git",
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        Some(repo),
        Duration::from_secs(10),
    )
    .await
    .ok()?;
    Some(PathBuf::from(out.trim())).filter(|p| p.is_dir())
}

// ---- watchers ----------------------------------------------------------------

/// What the watchers report to the service.
#[derive(Debug, Clone)]
pub(crate) enum TriggerEvent {
    Git {
        repo: PathBuf,
        hits: Vec<GitHit>,
    },
    Pr {
        repo: String,
        prs: Vec<(PullRequest, Vec<PrHit>)>,
        me: Option<String>,
    },
    /// New Linear issues, oldest first.
    Linear {
        issues: Vec<super::linear::LinearIssue>,
    },
    /// New files that settled in a watched folder (resolved path).
    Folder {
        folder: PathBuf,
        hits: Vec<super::folder::FolderHit>,
    },
}

/// What should be watched, from the enabled automations.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Wanted {
    /// Repository path → fetch interval (if any automation wants one).
    pub git: BTreeMap<PathBuf, Option<Duration>>,
    /// `owner/name` → poll interval (the shortest wanted).
    pub pr: BTreeMap<String, Duration>,
    /// The Linear connection, when an automation has a Linear trigger.
    pub linear: Option<String>,
    /// Resolved folder → whether any trigger wants its subfolders.
    pub folders: BTreeMap<PathBuf, bool>,
}

impl Wanted {
    pub(crate) fn add_git(&mut self, repo: PathBuf, fetch_minutes: Option<u32>) {
        let fetch = fetch_minutes
            .filter(|m| *m > 0)
            .map(|m| Duration::from_secs(u64::from(m.max(1)) * 60));
        let entry = self.git.entry(repo).or_insert(None);
        *entry = match (*entry, fetch) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }

    pub(crate) fn add_pr(&mut self, repo: String, minutes: Option<u32>) {
        let interval = minutes
            .map(|m| Duration::from_secs(u64::from(m) * 60))
            .unwrap_or(DEFAULT_PR_INTERVAL)
            .max(MIN_PR_INTERVAL);
        let entry = self.pr.entry(repo).or_insert(interval);
        *entry = (*entry).min(interval);
    }

    pub(crate) fn add_folder(&mut self, folder: PathBuf, recursive: bool) {
        *self.folders.entry(folder).or_insert(false) |= recursive;
    }
}

struct Running {
    config: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The live git watches and PR pollers.
pub(crate) struct Watchers {
    state_dir: PathBuf,
    events: mpsc::UnboundedSender<TriggerEvent>,
    git: HashMap<PathBuf, Running>,
    pr: HashMap<String, Running>,
    linear: Option<Running>,
    linear_auth: std::sync::Arc<dyn super::linear::LinearAuth>,
    folders: HashMap<PathBuf, Running>,
}

impl Watchers {
    pub(crate) fn new(
        state_dir: PathBuf,
        events: mpsc::UnboundedSender<TriggerEvent>,
        linear_auth: std::sync::Arc<dyn super::linear::LinearAuth>,
    ) -> Self {
        Self {
            state_dir,
            events,
            git: HashMap::new(),
            pr: HashMap::new(),
            linear: None,
            linear_auth,
            folders: HashMap::new(),
        }
    }

    /// Start what's wanted and not running, stop what isn't wanted.
    pub(crate) fn reconcile(&mut self, wanted: &Wanted) {
        self.git.retain(|repo, running| {
            wanted
                .git
                .get(repo)
                .is_some_and(|fetch| running.config == format!("{fetch:?}"))
        });
        for (repo, fetch) in &wanted.git {
            if self.git.contains_key(repo) {
                continue;
            }
            let task = tokio::spawn(watch_git(
                repo.clone(),
                *fetch,
                self.state_file("git", &repo.to_string_lossy()),
                self.events.clone(),
            ));
            self.git.insert(
                repo.clone(),
                Running {
                    config: format!("{fetch:?}"),
                    task,
                },
            );
        }
        self.pr.retain(|repo, running| {
            wanted
                .pr
                .get(repo)
                .is_some_and(|interval| running.config == format!("{interval:?}"))
        });
        for (repo, interval) in &wanted.pr {
            if self.pr.contains_key(repo) {
                continue;
            }
            let task = tokio::spawn(poll_prs(
                repo.clone(),
                *interval,
                self.state_file("pr", repo),
                self.events.clone(),
            ));
            self.pr.insert(
                repo.clone(),
                Running {
                    config: format!("{interval:?}"),
                    task,
                },
            );
        }
        self.reconcile_linear(wanted.linear.as_ref());
        // A folder watch that stops (nothing wants it, or it changed to or
        // from subfolders) takes its seen set along: the next watch starts
        // from a fresh baseline, as a re-enabled automation never catches
        // up. An engine restart drops no state file, so it still catches
        // the files that arrived while it was down.
        let stopped: Vec<(PathBuf, bool)> = self
            .folders
            .iter()
            .filter(|(folder, running)| {
                wanted.folders.get(*folder).map(bool::to_string).as_ref() != Some(&running.config)
            })
            .map(|(folder, running)| (folder.clone(), running.config == "true"))
            .collect();
        for (folder, recursive) in stopped {
            self.folders.remove(&folder);
            let _ = std::fs::remove_file(self.folder_state(&folder, recursive));
        }
        for (folder, recursive) in &wanted.folders {
            if self.folders.contains_key(folder) {
                continue;
            }
            let task = tokio::spawn(super::folder::watch(
                folder.clone(),
                *recursive,
                self.folder_state(folder, *recursive),
                self.events.clone(),
            ));
            self.folders.insert(
                folder.clone(),
                Running {
                    config: recursive.to_string(),
                    task,
                },
            );
        }
    }

    /// `connection` names the Linear connection; a new one (or none)
    /// restarts the poller, whose cursor survives.
    fn reconcile_linear(&mut self, connection: Option<&String>) {
        let config = connection.map(|c| format!("{:x}", Sha256::digest(c.as_bytes())));
        if self.linear.as_ref().map(|r| &r.config) == config.as_ref() {
            return;
        }
        self.linear = config.map(|config| Running {
            task: tokio::spawn(super::linear::poll(
                self.linear_auth.clone(),
                self.state_file("linear", "issues"),
                self.events.clone(),
            )),
            config,
        });
    }

    /// A folder's seen set, per scope: a watch with subfolders has its own.
    fn folder_state(&self, folder: &Path, recursive: bool) -> PathBuf {
        let key = folder.to_string_lossy();
        if recursive {
            self.state_file("folder", &format!("{key}\nrecursive"))
        } else {
            self.state_file("folder", &key)
        }
    }

    fn state_file(&self, kind: &str, key: &str) -> PathBuf {
        let digest = Sha256::digest(key.as_bytes());
        let name: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
        self.state_dir.join(format!("{kind}-{name}.json"))
    }
}

pub(super) fn load<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub(super) fn save<T: Serialize>(path: &Path, value: &T) {
    let result = serde_json::to_vec(value)
        .map_err(|e| crate::EngineError::Other(e.to_string()))
        .and_then(|bytes| super::store::write_atomic(path, &bytes));
    if let Err(err) = result {
        tracing::warn!(path = %path.display(), error = %err, "automation trigger state not saved");
    }
}

async fn watch_git(
    repo: PathBuf,
    fetch: Option<Duration>,
    state: PathBuf,
    events: mpsc::UnboundedSender<TriggerEvent>,
) {
    let Some(git_dir) = git_common_dir(&repo).await else {
        tracing::warn!(repo = %repo.display(), "automations: not a git repository; git trigger idle");
        return;
    };
    let (changed_tx, mut changed_rx) = mpsc::unbounded_channel::<()>();
    let hub = FsWatchHub::global();
    let watch_dir = git_dir.clone();
    let _watch = tokio::task::spawn_blocking(move || {
        hub.watch(&watch_dir, notify::RecursiveMode::Recursive, move |event| {
            let refs = event.need_rescan()
                || event.paths.iter().any(|p| {
                    let p = p.to_string_lossy();
                    p.contains("/refs/") || p.ends_with("packed-refs") || p.contains("\\refs\\")
                });
            if refs {
                let _ = changed_tx.send(());
            }
        })
    })
    .await
    .ok();
    let mut snapshot: Option<RefSnapshot> = load(&state);
    let mut repair = tokio::time::interval(GIT_REPAIR_POLL);
    let mut fetch_tick = fetch.map(|every| {
        let mut tick = tokio::time::interval(every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick
    });
    loop {
        tokio::select! {
            changed = changed_rx.recv() => {
                if changed.is_none() { return; }
                tokio::time::sleep(GIT_DEBOUNCE).await;
                while changed_rx.try_recv().is_ok() {}
            }
            _ = repair.tick() => {}
            _ = async {
                match fetch_tick.as_mut() {
                    Some(tick) => { tick.tick().await; }
                    None => std::future::pending::<()>().await,
                }
            } => {
                if let Err(err) = proc::run("git", &["fetch", "--all", "--prune", "--quiet"], Some(&repo), Duration::from_secs(300)).await {
                    tracing::debug!(repo = %repo.display(), error = %err, "automations: background fetch failed");
                }
            }
        }
        let cur = match read_refs(&repo).await {
            Ok(cur) => cur,
            Err(err) => {
                tracing::debug!(repo = %repo.display(), error = %err, "automations: reading refs failed");
                continue;
            }
        };
        // The first read seeds silently.
        if let Some(prev) = &snapshot {
            let hits = git_hits(prev, &cur);
            if !hits.is_empty()
                && events
                    .send(TriggerEvent::Git {
                        repo: repo.clone(),
                        hits,
                    })
                    .is_err()
            {
                return;
            }
        }
        if snapshot.as_ref() != Some(&cur) {
            save(&state, &cur);
            snapshot = Some(cur);
        }
    }
}

async fn poll_prs(
    repo: String,
    interval: Duration,
    state: PathBuf,
    events: mpsc::UnboundedSender<TriggerEvent>,
) {
    let mut snapshot: Option<BTreeMap<u64, PullRequest>> = load(&state);
    let mut me: Option<String> = None;
    let mut tick = tokio::time::interval(interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut backoff = interval;
    loop {
        tick.tick().await;
        if me.is_none() {
            me = gh_login().await;
        }
        let cur = match fetch_prs(&repo).await {
            Ok(cur) => {
                backoff = interval;
                cur
            }
            Err(err) => {
                tracing::debug!(repo, error = %err, "automations: PR poll failed");
                // Rate limits and outages: back off up to 30 minutes.
                backoff = (backoff * 2).min(Duration::from_secs(30 * 60));
                tokio::time::sleep(backoff.saturating_sub(interval)).await;
                continue;
            }
        };
        if let Some(prev) = &snapshot {
            let prs: Vec<(PullRequest, Vec<PrHit>)> = cur
                .values()
                .filter_map(|pr| {
                    let hits = pr_hits(prev.get(&pr.number), pr, me.as_deref());
                    (!hits.is_empty()).then(|| (pr.clone(), hits))
                })
                .collect();
            if !prs.is_empty()
                && events
                    .send(TriggerEvent::Pr {
                        repo: repo.clone(),
                        prs,
                        me: me.clone(),
                    })
                    .is_err()
            {
                return;
            }
        }
        // Keep PRs that dropped out of the window, so one that returns isn't "new".
        let mut merged = snapshot.take().unwrap_or_default();
        merged.extend(cur);
        while merged.len() > 4 * (OPEN_PRS + MERGED_PRS) {
            let oldest = *merged.keys().next().expect("non-empty");
            merged.remove(&oldest);
        }
        save(&state, &merged);
        snapshot = Some(merged);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recorded `gh api graphql` reply (trimmed to what the parser reads).
    fn recorded() -> serde_json::Value {
        serde_json::json!({ "data": { "repository": {
            "open": { "nodes": [{
                "number": 12, "title": "Fix login", "body": "Body", "url": "https://github.com/o/r/pull/12",
                "isDraft": false, "merged": false, "state": "OPEN", "mergeCommit": null,
                "authorAssociation": "MEMBER", "author": { "login": "octocat" },
                "baseRefName": "main", "headRefName": "fix/login", "headRefOid": "bbbbbbbbbb",
                "labels": { "nodes": [{ "name": "bug" }] },
                "reviewRequests": { "nodes": [{ "requestedReviewer": { "login": "hubot" } }] },
                "reviews": { "nodes": [{ "id": "R1", "author": { "login": "hubot" }, "authorAssociation": "MEMBER", "state": "CHANGES_REQUESTED", "body": "Please rename" }] },
                "comments": { "nodes": [{ "id": "C1", "author": { "login": "hubot" }, "authorAssociation": "MEMBER", "body": "/halterio fix the lint" }] },
                "reviewThreads": { "nodes": [{ "comments": { "nodes": [{ "id": "T1", "author": { "login": "octocat" }, "authorAssociation": "MEMBER", "body": "nit" }] } }] },
                "commits": { "nodes": [{ "commit": { "oid": "bbbbbbbbbb", "checkSuites": { "nodes": [
                    { "databaseId": 7, "status": "COMPLETED", "conclusion": "FAILURE", "app": { "slug": "github-actions" } },
                    { "databaseId": 8, "status": "COMPLETED", "conclusion": "SUCCESS", "app": { "slug": "vercel" } }
                ] } } }] }
            }] },
            "merged": { "nodes": [{
                "number": 9, "title": "Old", "body": "", "url": "", "isDraft": false, "merged": true, "state": "MERGED",
                "mergeCommit": { "oid": "mmmm" }, "authorAssociation": "OWNER", "author": { "login": "me" },
                "baseRefName": "main", "headRefName": "old", "headRefOid": "cccc",
                "labels": { "nodes": [] }, "reviewRequests": { "nodes": [] }, "reviews": { "nodes": [] },
                "comments": { "nodes": [] }, "reviewThreads": { "nodes": [] }, "commits": { "nodes": [] }
            }] }
        } } })
    }

    #[test]
    fn parses_a_recorded_reply() {
        let prs = parse_prs(&recorded()).unwrap();
        let pr = &prs[&12];
        assert_eq!(pr.author, "octocat");
        assert_eq!(pr.labels, vec!["bug"]);
        assert_eq!(pr.review_requests, vec!["hubot"]);
        assert_eq!(pr.review_comments.len(), 1);
        let ci = pr.ci.as_ref().unwrap();
        assert_eq!(ci.state, CiState::Failed);
        assert_eq!(ci.failing, vec!["github-actions"]);
        assert_eq!(ci.suite_id, "7");
        assert!(prs[&9].merged && !prs[&9].open);
        assert!(
            parse_prs(&serde_json::json!({ "errors": [{ "message": "Bad credentials" }] }))
                .is_err()
        );
    }

    #[test]
    fn diffing_polls_yields_events() {
        let cur = parse_prs(&recorded()).unwrap()[&12].clone();
        let mut prev = cur.clone();
        prev.head_sha = "aaaaaaaaaa".into();
        prev.labels.clear();
        prev.review_requests.clear();
        prev.reviews.clear();
        prev.comments.clear();
        prev.review_comments.clear();
        prev.ci = Some(Ci {
            head_sha: "aaaaaaaaaa".into(),
            state: CiState::Passed,
            suite_id: "3".into(),
            failing: vec![],
        });
        let hits = pr_hits(Some(&prev), &cur, Some("octocat"));
        let events: Vec<PrEvent> = hits.iter().map(|h| h.event).collect();
        assert!(events.contains(&PrEvent::Pushed));
        assert!(events.contains(&PrEvent::LabelAdded));
        assert!(events.contains(&PrEvent::ReviewRequested));
        assert!(events.contains(&PrEvent::ReviewSubmitted));
        assert!(events.contains(&PrEvent::CiFailed));
        assert!(events.contains(&PrEvent::CommentCommand));
        // octocat's own thread comment is a command candidate but not a review comment.
        let review_comments: Vec<&str> = hits
            .iter()
            .filter(|h| h.event == PrEvent::ReviewComment)
            .map(|h| h.event_id.as_str())
            .collect();
        assert_eq!(review_comments, vec!["pr:12:comment:C1"]);
        let ci = hits.iter().find(|h| h.event == PrEvent::CiFailed).unwrap();
        assert_eq!(ci.event_id, "pr:12:ci_failed:bbbbbbb:7");
        // The same poll again: nothing new.
        assert!(pr_hits(Some(&cur), &cur, Some("octocat")).is_empty());
    }

    #[test]
    fn new_and_ready_prs_are_opened() {
        let mut pr = parse_prs(&recorded()).unwrap()[&12].clone();
        let hits = pr_hits(None, &pr, None);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].event, PrEvent::Opened);
        let mut draft = pr.clone();
        draft.draft = true;
        assert!(pr_hits(None, &draft, None).is_empty());
        pr.ci = draft.ci.clone();
        let ready = pr_hits(Some(&draft), &pr, None);
        assert_eq!(ready[0].event_id, "pr:12:opened:ready");
    }

    #[test]
    fn ref_diffs() {
        let prev = parse_refs(
            "refs/heads/main aaa\nrefs/remotes/origin/HEAD xxx\nrefs/remotes/origin/main aaa\nrefs/tags/v1 t1\n",
        );
        assert!(!prev.contains_key("refs/remotes/origin/HEAD"));
        let cur = parse_refs(
            "refs/heads/main bbb\nrefs/remotes/origin/main aaa\nrefs/heads/feature ccc\nrefs/tags/v1 t9\nrefs/tags/v2 t2\n",
        );
        let hits = git_hits(&prev, &cur);
        let names: Vec<(&str, GitEvent)> =
            hits.iter().map(|h| (h.name.as_str(), h.event)).collect();
        assert_eq!(
            names,
            vec![
                ("feature", GitEvent::BranchUpdated),
                ("main", GitEvent::BranchUpdated),
                ("v2", GitEvent::TagCreated),
            ]
        );
    }

    #[test]
    fn wanted_takes_the_shortest_interval() {
        let mut wanted = Wanted::default();
        wanted.add_pr("o/r".into(), None);
        wanted.add_pr("o/r".into(), Some(0));
        assert_eq!(wanted.pr["o/r"], MIN_PR_INTERVAL);
        wanted.add_git("/repo".into(), None);
        wanted.add_git("/repo".into(), Some(15));
        assert_eq!(
            wanted.git[Path::new("/repo")],
            Some(Duration::from_secs(900))
        );
        // One watch per folder; subfolders when any trigger wants them.
        wanted.add_folder("/in".into(), false);
        wanted.add_folder("/in".into(), true);
        wanted.add_folder("/in".into(), false);
        assert_eq!(wanted.folders.len(), 1);
        assert!(wanted.folders[Path::new("/in")]);
    }

    struct NoLinear;

    #[async_trait::async_trait]
    impl super::super::linear::LinearAuth for NoLinear {
        async fn authorization(&self) -> Result<String, String> {
            Err("not connected".into())
        }
    }

    /// A folder's seen set lives as long as its watch: turned off, or
    /// switched to subfolders, the next watch takes a fresh baseline. An
    /// engine restart (the registry dropped, no reconcile) keeps it.
    #[tokio::test]
    async fn a_stopped_folder_watch_forgets_its_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path().join("triggers");
        std::fs::create_dir_all(&state_dir).unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut watchers = Watchers::new(state_dir, tx, std::sync::Arc::new(NoLinear));
        // Never created: the spawned watch can't save anything itself.
        let folder = dir.path().join("in");
        let flat = watchers.folder_state(&folder, false);
        let deep = watchers.folder_state(&folder, true);
        assert_ne!(flat, deep, "each scope keeps its own seen set");
        let seen = super::super::folder::Seen {
            files: ["/in/a.txt".to_string()].into(),
        };
        let wanting = |recursive: bool| {
            let mut wanted = Wanted::default();
            wanted.add_folder(folder.clone(), recursive);
            wanted
        };

        watchers.reconcile(&wanting(false));
        save(&flat, &seen);
        watchers.reconcile(&wanting(false));
        assert!(flat.exists(), "the same watch keeps its baseline");

        watchers.reconcile(&wanting(true));
        assert!(!flat.exists(), "the flat watch stopped");
        assert_eq!(watchers.folders.len(), 1);
        save(&deep, &seen);

        watchers.reconcile(&Wanted::default());
        assert!(!deep.exists(), "nothing watches the folder any more");
        assert!(watchers.folders.is_empty());

        watchers.reconcile(&wanting(false));
        save(&flat, &seen);
        drop(watchers);
        assert!(flat.exists(), "a restart keeps the baseline");
    }
}
