//! A bug hears when its crew's pull requests change (docs/design/hive.md §5,
//! step H4).
//!
//! A crew report wakes a lead when a crew session's turn ends
//! (`parent_wake`). What happens to the pull request after that (checks
//! finishing, a review, a merge) happened nowhere the lead could see, and the
//! person had to relay it. This module tells the lead itself.
//!
//! It reads nothing on its own. The pull request sweep
//! (`session_pull_requests`) already rereads every linked pull request on its
//! cadence; for a link of a crew session whose bug lives here, that read also
//! carries the head commit, its checks and the review decision (one `gh` call,
//! the one "Fix failing checks" uses), and lands in [`HiveWake::note_read`].
//! After each sweep [`HiveWake::review`] compares what the lead was last told
//! with what the reads say now, and sends what is news:
//!
//! - every check on the head finished and at least one failed (once a head);
//! - checks pass again after a failure the lead was told about;
//! - a review asks for changes, or approves;
//! - it merged, or was closed without merging.
//!
//! A clean pull request's checks passing is not news, nor is a check that is
//! still running. Each pull request's news is told once: what the lead was
//! told is saved (`hive-wake.json` beside the engine's other stores), so a
//! restart neither repeats it nor loses a merge that happened while the engine
//! was down. A pull request first seen (a new link, an upgrade) is taken as it
//! is, without news.
//!
//! What is not told:
//!
//! - News the crew session will report itself: while it runs a turn its lead
//!   gave it, its checks and its merge are its own to report when the turn
//!   ends (`parent_wake`). Reviews are told anyway: they come from people.
//! - A failure its "Fix failing checks" switch (IM4) asks the crew session to
//!   fix on its own.
//! - Anything for a bug that left the Hive, is settled, was deleted, or has
//!   pull request news turned off (`HiveBug::pull_request_news`, a switch in
//!   the bug's synced row so it reaches a bug on any computer). Its saved
//!   state is forgotten, so turning it on again doesn't replay old news.
//! - A pull request of a session that isn't the bug's crew.
//!
//! Cost: the lead's plan pays for every wake, so news is batched. A bug's news
//! goes out as one message once nothing about it changed for
//! [`Timing::debounce`] (or it has waited [`Timing::max_hold`]), at most once
//! in [`Timing::gap`], and only while the bug isn't mid-turn and has nothing
//! queued. A typical pull request wakes its lead once or twice: approved and
//! merged (often one batch); a failure and its fix add two more.
//!
//! Crew sessions on another computer: the reads with checks are that
//! computer's, so the lead hears only their merges and closes, from the state
//! the synced links carry.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use halterio_proto::auto_fix_ci::{Checks, FailedCheck, failed_checks};
use halterio_proto::session_pull_requests::SessionPullRequest;
use halterio_proto::view::{Indicator, effective_indicator};
use halterio_proto::{ChangeRequestState, Chat, Session, SidebarPreferencesState};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::DocHost;
use crate::auto_fix_ci::{DocHostRequests, FixRequests, PullRequestCi};
use crate::workspace_host::WorkspaceHost;

pub const STORE_FILE: &str = "hive-wake.json";

/// The first line of every message this module sends a bug.
pub const NEWS_HEADER: &str =
    "[Pull request news about your crew, from Halterio. Nobody typed this.]";

/// How many failed checks a message names.
const FAILED_SHOWN: usize = 5;

/// Whether `prompt` is news this module sent ([`message`]).
pub fn is_news(prompt: &str) -> bool {
    prompt.lines().next() == Some(NEWS_HEADER)
}

/// How long news waits before it goes out.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// Nothing about a bug's news changed for this long: send it. A sweep
    /// reads an open pull request every minute, so two pull requests whose
    /// checks finish a sweep apart still go as one message.
    pub debounce: Duration,
    /// News that keeps changing goes out after this long anyway.
    pub max_hold: Duration,
    /// At most one message a bug in this long; what comes meanwhile waits and
    /// goes with the next.
    pub gap: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            debounce: Duration::from_secs(90),
            max_hold: Duration::from_secs(10 * 60),
            gap: Duration::from_secs(5 * 60),
        }
    }
}

/// How requests reach a bug and what its crew is doing. A trait so tests can
/// stand in for the session docs.
pub trait BugMail: Send + Sync {
    /// Whether messages wait in the session's queue.
    fn queued(&self, chat_id: &str) -> bool;
    /// Start a turn in `chat` with `text`.
    fn send(&self, chat: &Chat, text: &str) -> Result<(), String>;
    /// Whether the crew session's latest prompt came from a lead of its bug
    /// (its parent or, H13, another of the bug's leads), so the end of the
    /// turn it runs is reported (`parent_wake::report_to`).
    fn lead_drove(&self, crew: &Chat) -> bool;
}

/// [`BugMail`] through the session docs, as `parent_wake` sends its reports.
pub struct DocHostMail {
    requests: DocHostRequests,
}

impl DocHostMail {
    pub fn new(doc_host: DocHost, workspace: WorkspaceHost) -> Self {
        Self {
            requests: DocHostRequests {
                doc_host,
                workspace,
            },
        }
    }
}

impl BugMail for DocHostMail {
    fn queued(&self, chat_id: &str) -> bool {
        self.requests.queued(chat_id)
    }

    fn send(&self, chat: &Chat, text: &str) -> Result<(), String> {
        self.requests.send(chat, text)
    }

    fn lead_drove(&self, crew: &Chat) -> bool {
        let Ok(handle) = self.requests.doc_host.open(&crew.id) else {
            return false;
        };
        let Ok(commands) = handle.doc().read_commands() else {
            return false;
        };
        // H13: any lead of the crew session's bug that drove it hears the
        // end of the turn, not only its parent.
        crate::parent_wake::report_to(
            &self.requests.workspace,
            crew,
            crate::parent_wake::driver(&commands),
        )
        .is_some()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum PrState {
    #[default]
    Open,
    Merged,
    Closed,
}

impl From<ChangeRequestState> for PrState {
    fn from(state: ChangeRequestState) -> Self {
        match state {
            ChangeRequestState::Open => Self::Open,
            ChangeRequestState::Merged => Self::Merged,
            ChangeRequestState::Closed => Self::Closed,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum CheckState {
    #[default]
    None,
    Running,
    Passed,
    Failed,
}

impl From<Checks> for CheckState {
    fn from(checks: Checks) -> Self {
        match checks {
            Checks::None => Self::None,
            Checks::Running => Self::Running,
            Checks::Passed => Self::Passed,
            Checks::Failed => Self::Failed,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Review {
    /// No decision, or one still required.
    #[default]
    None,
    Approved,
    ChangesRequested,
}

impl Review {
    fn of(decision: &str) -> Self {
        match decision {
            "APPROVED" => Self::Approved,
            "CHANGES_REQUESTED" => Self::ChangesRequested,
            _ => Self::None,
        }
    }
}

/// What the lead was last told about one pull request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Told {
    state: PrState,
    head: String,
    checks: CheckState,
    review: Review,
    /// A failure was told and no pass since.
    #[serde(default)]
    failing: bool,
}

/// A read with checks, as [`HiveWake::note_read`] keeps it.
#[derive(Clone, Debug, PartialEq)]
struct Read {
    head: String,
    checks: CheckState,
    failed: Vec<FailedCheck>,
    review: Review,
}

/// What the reads say now about one pull request.
#[derive(Clone, Debug, PartialEq)]
struct Now {
    state: PrState,
    head: String,
    checks: CheckState,
    failed: Vec<FailedCheck>,
    review: Review,
}

impl Now {
    fn told(&self) -> Told {
        Told {
            state: self.state,
            head: self.head.clone(),
            checks: self.checks,
            review: self.review,
            failing: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum News {
    Approved,
    ChangesRequested,
    Merged,
    Closed,
    ChecksFailed {
        head: String,
        failed: Vec<FailedCheck>,
    },
    ChecksPass,
}

impl News {
    fn about_checks(&self) -> bool {
        matches!(self, Self::ChecksFailed { .. } | Self::ChecksPass)
    }

    fn about_state(&self) -> bool {
        matches!(self, Self::Merged | Self::Closed)
    }
}

/// What changed since the lead was last told.
fn news(told: &Told, now: &Now) -> Vec<News> {
    // Merged or closed, and told: nothing about it is news any more.
    if told.state != PrState::Open && now.state != PrState::Open {
        return Vec::new();
    }
    let mut out = Vec::new();
    if now.review != told.review {
        match now.review {
            Review::Approved => out.push(News::Approved),
            Review::ChangesRequested => out.push(News::ChangesRequested),
            Review::None => {}
        }
    }
    match now.state {
        PrState::Merged => out.push(News::Merged),
        PrState::Closed => out.push(News::Closed),
        // Open, or reopened: its checks are news again.
        PrState::Open => {}
    }
    if now.state != PrState::Open {
        return out;
    }
    if now.checks == CheckState::Failed
        && (told.checks != CheckState::Failed || told.head != now.head)
    {
        out.push(News::ChecksFailed {
            head: now.head.clone(),
            failed: now.failed.clone(),
        });
    } else if now.checks == CheckState::Passed && told.failing {
        out.push(News::ChecksPass);
    }
    out
}

/// `told` once `news` about `now` is settled, told (`spoken`) or let go: the
/// matching fields follow `now`. Only a failure told counts as one the lead
/// must hear the end of. What is never news (a reopen, a review taken back, a
/// pass after a failure nobody was told about) is settled every time.
fn settle(told: &mut Told, now: &Now, news: &[News], spoken: bool) {
    for item in news {
        match item {
            News::Approved | News::ChangesRequested => told.review = now.review,
            News::Merged | News::Closed => told.state = now.state,
            News::ChecksFailed { .. } => {
                told.head = now.head.clone();
                told.checks = now.checks;
                told.failing |= spoken;
            }
            News::ChecksPass => {
                told.head = now.head.clone();
                told.checks = now.checks;
                told.failing = false;
            }
        }
    }
    // A reopened pull request starts over as open.
    if now.state == PrState::Open {
        told.state = PrState::Open;
    }
    // A review taken back (a new push dismissed it) isn't news, but the next
    // decision is.
    if now.review == Review::None {
        told.review = Review::None;
    }
    // A pass that ended a failure nobody was told about: nothing to say later.
    if now.checks == CheckState::Passed && !told.failing {
        told.head = now.head.clone();
        told.checks = now.checks;
    }
}

/// News waiting for its bug, per pull request.
#[derive(Clone, Debug)]
struct Waiting {
    news: Vec<News>,
    since: Instant,
    changed: Instant,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    /// `<bug>\n<url>` → what that bug was told about that pull request.
    #[serde(default)]
    told: BTreeMap<String, Told>,
}

#[derive(Default)]
struct State {
    stored: Stored,
    reads: HashMap<String, Read>,
    waiting: HashMap<String, Waiting>,
    last_sent: HashMap<String, Instant>,
}

fn key(bug: &str, url: &str) -> String {
    format!("{bug}\n{url}")
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A bug's news to go out now: its pull requests' news, and whether it is
/// held for the bug's resume rather than sent (H11).
type Delivery<'w> = (&'w Chat, Vec<(&'w Watched<'w>, Vec<News>)>, bool);

/// One crew pull request a bug watches.
struct Watched<'a> {
    bug: &'a Chat,
    crew: &'a Chat,
    link: &'a SessionPullRequest,
}

#[derive(Clone)]
pub struct HiveWake {
    inner: Arc<Inner>,
}

struct Inner {
    workspace: WorkspaceHost,
    mail: Arc<dyn BugMail>,
    store_path: PathBuf,
    timing: Timing,
    state: Mutex<State>,
    /// What waits for paused bugs (H11).
    held: Arc<crate::hive_pause::HeldStore>,
}

impl HiveWake {
    pub fn new(workspace: WorkspaceHost, mail: Arc<dyn BugMail>, store_root: &Path) -> Self {
        Self::with_timing(workspace, mail, store_root, Timing::default())
    }

    pub fn with_timing(
        workspace: WorkspaceHost,
        mail: Arc<dyn BugMail>,
        store_root: &Path,
        timing: Timing,
    ) -> Self {
        let store_path = store_root.join(STORE_FILE);
        let stored = std::fs::read(&store_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            inner: Arc::new(Inner {
                workspace,
                mail,
                store_path,
                timing,
                state: Mutex::new(State {
                    stored,
                    ..State::default()
                }),
                held: crate::hive_pause::HeldStore::at(store_root),
            }),
        }
    }

    /// The leads whose pull request news goes out from here: bugs in the
    /// Hive with the switch on, and their other conversations (H13; the
    /// switch is the bug's), each session on this computer and not settled.
    /// A crew session's news goes to the lead that started it.
    fn bugs<'a>(
        preferences: &SidebarPreferencesState,
        chats: &'a [Chat],
        hosted: &HashSet<&str>,
    ) -> HashMap<&'a str, &'a Chat> {
        let news_on = |id: &str| {
            halterio_proto::hive::bug(&preferences.hive, id).is_some_and(|bug| bug.pull_request_news)
        };
        // A conversation leads only while its bug's session is known and on
        // its computer (`hive_threads::bug_here`): a deleted bug's
        // conversations are plain sessions.
        let bug_beside = |bug_id: &str, conversation: &Chat| {
            chats
                .iter()
                .any(|bug| bug.id == bug_id && bug.device_id == conversation.device_id)
        };
        chats
            .iter()
            .filter(|chat| {
                hosted.contains(chat.id.as_str())
                    && (news_on(&chat.id)
                        || (chat.is_top_level()
                            && halterio_proto::hive::bug_of(
                                &preferences.hive_threads,
                                &preferences.hive,
                                &chat.id,
                            )
                            .is_some_and(|bug| news_on(bug) && bug_beside(bug, chat))))
            })
            .map(|chat| (chat.id.as_str(), chat))
            .collect()
    }

    fn watched<'a>(
        preferences: &'a SidebarPreferencesState,
        chats: &'a [Chat],
        hosted: &HashSet<&str>,
    ) -> Vec<Watched<'a>> {
        let bugs = Self::bugs(preferences, chats, hosted);
        if bugs.is_empty() {
            return Vec::new();
        }
        let crew: HashMap<&str, (&Chat, &Chat)> = chats
            .iter()
            .filter_map(|chat| {
                let bug = bugs.get(chat.parent_chat_id.as_deref()?)?;
                Some((chat.id.as_str(), (*bug, chat)))
            })
            .collect();
        preferences
            .pull_requests
            .iter()
            .filter(|link| link.is_visible())
            .filter_map(|link| {
                let (bug, crew) = crew.get(link.session_id.as_str())?;
                Some(Watched { bug, crew, link })
            })
            .collect()
    }

    /// Whether a read of the pull request all of `linked` point at should
    /// carry its checks and review: one of them is an open (or unread) link
    /// of a crew session whose bug's news goes out from here.
    pub fn watches(
        preferences: &SidebarPreferencesState,
        chats: &[Chat],
        hosted: &HashSet<&str>,
        linked: &[SessionPullRequest],
    ) -> bool {
        let watched = Self::watched(preferences, chats, hosted);
        linked.iter().any(|link| {
            link.summary
                .as_ref()
                .is_none_or(|summary| summary.state == ChangeRequestState::Open)
                && watched
                    .iter()
                    .any(|w| w.link.session_id == link.session_id && w.link.url == link.url)
        })
    }

    /// A read of `url` with its checks landed.
    pub fn note_read(&self, url: &str, ci: &PullRequestCi) {
        let read = Read {
            head: ci.head.clone(),
            checks: Checks::of(&ci.checks).into(),
            failed: failed_checks(&ci.checks),
            review: Review::of(&ci.review_decision),
        };
        lock(&self.inner.state).reads.insert(url.to_owned(), read);
    }

    /// Compare what each bug was told with what the reads say, and send each
    /// bug that is free its news. `hosted` holds the sessions on this computer
    /// that aren't settled; `sessions` their live state.
    pub fn review(
        &self,
        chats: &[Chat],
        hosted: &HashSet<&str>,
        sessions: &[Session],
        at: Instant,
    ) {
        let preferences = self.inner.workspace.sidebar_preferences_snapshot();
        let watched = Self::watched(&preferences, chats, hosted);
        let now_utc = Utc::now();
        let busy = |id: &str| {
            let live = sessions.iter().find(|session| session.chat_id == id);
            matches!(
                effective_indicator(live, now_utc),
                Indicator::Working | Indicator::AwaitingInput
            )
        };
        let mut changed = false;
        let mut state = lock(&self.inner.state);
        let keys: HashSet<String> = watched
            .iter()
            .map(|w| key(&w.bug.id, &w.link.url))
            .collect();
        // A bug gone, settled or quiet, a link gone: forget it all.
        let before = state.stored.told.len();
        state.stored.told.retain(|k, _| keys.contains(k));
        changed |= state.stored.told.len() != before;
        state.waiting.retain(|k, _| keys.contains(k));
        let urls: HashSet<&str> = watched.iter().map(|w| w.link.url.as_str()).collect();
        state.reads.retain(|url, _| urls.contains(url.as_str()));
        let bugs: HashSet<&str> = watched.iter().map(|w| w.bug.id.as_str()).collect();
        state.last_sent.retain(|bug, _| bugs.contains(bug.as_str()));
        // Crew sessions running a turn their lead gave them: asked once.
        let mut reporting: HashMap<&str, bool> = HashMap::new();
        for w in &watched {
            let Some(summary) = &w.link.summary else {
                continue;
            };
            let k = key(&w.bug.id, &w.link.url);
            let read = state.reads.get(&w.link.url).cloned();
            let told = state.stored.told.get(&k).cloned();
            let now = match (&read, &told) {
                (Some(read), _) => Now {
                    state: summary.state.into(),
                    head: read.head.clone(),
                    checks: read.checks,
                    failed: read.failed.clone(),
                    review: read.review,
                },
                // No read with checks since the engine started: only the
                // state can be news.
                (None, Some(told)) => Now {
                    state: summary.state.into(),
                    head: told.head.clone(),
                    checks: told.checks,
                    failed: Vec::new(),
                    review: told.review,
                },
                // Read here, but not yet: wait for the read to take it as it
                // is. On another computer: its state is all there will be.
                (None, None) if hosted.contains(w.crew.id.as_str()) => continue,
                (None, None) => Now {
                    state: summary.state.into(),
                    head: String::new(),
                    checks: CheckState::None,
                    failed: Vec::new(),
                    review: Review::None,
                },
            };
            let Some(mut told) = told else {
                // First seen: taken as it is.
                tracing::debug!(bug = %w.bug.id, url = %w.link.url, "crew pull request watched");
                state.stored.told.insert(k, now.told());
                changed = true;
                continue;
            };
            let all = news(&told, &now);
            // What isn't the lead's to hear.
            let reports = *reporting
                .entry(w.crew.id.as_str())
                .or_insert_with(|| busy(&w.crew.id) && self.inner.mail.lead_drove(w.crew));
            let fixes = preferences.auto_fix_ci.is_on(w.link);
            let (quiet, tell): (Vec<News>, Vec<News>) = all.into_iter().partition(|item| {
                (reports && (item.about_checks() || item.about_state()))
                    || (fixes && matches!(item, News::ChecksFailed { .. }))
            });
            let before = told.clone();
            settle(&mut told, &now, &quiet, false);
            if told != before {
                if !quiet.is_empty() {
                    tracing::debug!(bug = %w.bug.id, url = %w.link.url, ?quiet, "crew pull request news left to the crew");
                }
                state.stored.told.insert(k.clone(), told);
                changed = true;
            }
            if tell.is_empty() {
                state.waiting.remove(&k);
                continue;
            }
            match state.waiting.get_mut(&k) {
                Some(waiting) if waiting.news == tell => {}
                Some(waiting) => {
                    waiting.news = tell;
                    waiting.changed = at;
                }
                None => {
                    state.waiting.insert(
                        k,
                        Waiting {
                            news: tell,
                            since: at,
                            changed: at,
                        },
                    );
                }
            }
        }
        // Each free bug whose news has settled gets it, in one message. A
        // paused bug's is held for it as soon as it settles (H11).
        let timing = self.inner.timing;
        let paused: HashSet<&str> = preferences
            .hive
            .iter()
            .filter(|bug| bug.paused)
            .map(|bug| bug.session_id.as_str())
            .collect();
        // H13: a paused bug's other conversations wait with it; what they
        // hear is held for the bug's one resume message.
        let held_for = |lead: &str| -> String {
            halterio_proto::hive::bug_of(&preferences.hive_threads, &preferences.hive, lead)
                .unwrap_or(lead)
                .to_owned()
        };
        let mut deliveries: Vec<Delivery<'_>> = Vec::new();
        for bug in bugs {
            let items: Vec<(&Watched<'_>, &Waiting)> = watched
                .iter()
                .filter(|w| w.bug.id == bug)
                .filter_map(|w| Some((w, state.waiting.get(&key(&w.bug.id, &w.link.url))?)))
                .collect();
            let Some(first) = items.first() else {
                continue;
            };
            let settled = items
                .iter()
                .all(|(_, waiting)| at.duration_since(waiting.changed) >= timing.debounce)
                || items
                    .iter()
                    .any(|(_, waiting)| at.duration_since(waiting.since) >= timing.max_hold);
            let spaced = state
                .last_sent
                .get(bug)
                .is_none_or(|sent| at.duration_since(*sent) >= timing.gap);
            let held = paused.contains(held_for(bug).as_str());
            if !settled
                || (!held && (!spaced || busy(bug) || self.inner.mail.queued(bug)))
            {
                continue;
            }
            let bug_chat = first.0.bug;
            deliveries.push((
                bug_chat,
                items
                    .into_iter()
                    .map(|(w, waiting)| (w, waiting.news.clone()))
                    .collect(),
                held,
            ));
        }
        // The held keys of what was settled, to let go once that is saved.
        let mut settled: Vec<(String, Vec<String>)> = Vec::new();
        for (bug, items, held) in deliveries {
            let keys: Vec<String> = items
                .iter()
                .map(|(w, _)| {
                    held_key(&w.link.url, state.stored.told.get(&key(&w.bug.id, &w.link.url)))
                })
                .collect();
            let held_by = held_for(&bug.id);
            let outcome = if held {
                for ((w, news), held_key) in items.iter().zip(&keys) {
                    self.inner.held.hold(
                        &held_by,
                        crate::hive_pause::HeldKind::News,
                        block(w, news),
                        Some(held_key.clone()),
                    );
                }
                tracing::info!(bug = %bug.id, pull_requests = items.len(), "held pull request news for a paused bug");
                Ok(())
            } else {
                // News held before a restart found it again goes with the
                // resume message, not now.
                let fresh: Vec<(&Watched<'_>, Vec<News>)> = items
                    .iter()
                    .zip(&keys)
                    .filter(|(_, held_key)| !self.inner.held.taken(&held_by, held_key))
                    .map(|((w, news), _)| (*w, news.clone()))
                    .collect();
                if fresh.is_empty() {
                    Ok(())
                } else {
                    state.last_sent.insert(bug.id.clone(), at);
                    let sent = self.inner.mail.send(bug, &message(&fresh));
                    if sent.is_ok() {
                        tracing::info!(bug = %bug.id, pull_requests = fresh.len(), "told a bug its crew's pull request news");
                    }
                    sent
                }
            };
            match outcome {
                Ok(()) => {
                    settled.push((held_by.clone(), keys));
                    for (w, told_news) in items {
                        let k = key(&w.bug.id, &w.link.url);
                        state.waiting.remove(&k);
                        let read = state.reads.get(&w.link.url).cloned();
                        if let Some(told) = state.stored.told.get_mut(&k) {
                            let now = Now {
                                state: w
                                    .link
                                    .summary
                                    .as_ref()
                                    .map_or(told.state, |summary| summary.state.into()),
                                head: read.as_ref().map_or(told.head.clone(), |r| r.head.clone()),
                                checks: read.as_ref().map_or(told.checks, |r| r.checks),
                                failed: Vec::new(),
                                review: read.as_ref().map_or(told.review, |r| r.review),
                            };
                            settle(told, &now, &told_news, true);
                            changed = true;
                        }
                    }
                }
                // Tried again after the gap.
                Err(error) => {
                    tracing::warn!(bug = %bug.id, %error, "telling a bug its pull request news failed")
                }
            }
        }
        let stored = changed.then(|| serde_json::to_vec_pretty(&state.stored));
        drop(state);
        if let Some(Ok(bytes)) = stored
            && self.save(&bytes)
        {
            for (bug, keys) in settled {
                self.inner.held.settled(&bug, &keys);
            }
        }
    }

    /// Whether it was written.
    fn save(&self, bytes: &[u8]) -> bool {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.inner.store_path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.inner.store_path.with_extension("json.tmp");
            std::fs::write(&tmp, bytes)?;
            std::fs::rename(&tmp, &self.inner.store_path)
        };
        if let Err(error) = write() {
            tracing::warn!(%error, "saving the Hive's pull request news failed");
            return false;
        }
        true
    }
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

fn line(item: &News, url: &str) -> String {
    match item {
        News::Approved => "It was approved.".into(),
        News::ChangesRequested => {
            // Halterio's tool, not `gh`: a held lead has no GitHub login
            // (review F2-2), and the tool reaches its crew's pull requests.
            format!(
                "A review asks for changes (`{}` with {url} shows it).",
                halterio_proto::run_pull_requests::COMMENTS_TOOL
            )
        }
        News::Merged => "It was merged.".into(),
        News::Closed => "It was closed without merging.".into(),
        News::ChecksPass => "Its checks pass again.".into(),
        News::ChecksFailed { head, failed } => {
            let mut names: Vec<String> = failed
                .iter()
                .take(FAILED_SHOWN)
                .map(|check| {
                    if check.link.is_empty() {
                        check.name.clone()
                    } else {
                        format!("{} ({})", check.name, check.link)
                    }
                })
                .collect();
            if failed.len() > FAILED_SHOWN {
                names.push(format!("{} more", failed.len() - FAILED_SHOWN));
            }
            let at = head.get(..7).unwrap_or(head);
            let count = match failed.len() {
                0 => "some".to_owned(),
                n => n.to_string(),
            };
            let mut text = format!("Its checks finished on {at} and {count} failed");
            if !names.is_empty() {
                text.push_str(": ");
                text.push_str(&names.join(", "));
            }
            text.push('.');
            text
        }
    }
}

/// The message a bug gets: the pull requests in a block each, in the style
/// of a crew report.
fn message(items: &[(&Watched<'_>, Vec<News>)]) -> String {
    let blocks: Vec<String> = items.iter().map(|(w, news)| block(w, news)).collect();
    format!(
        "{NEWS_HEADER}\n\n{}\n\nAct on what needs it (send_message gives a crew session its next step; read_chat shows what it did), or tell the person what needs them. If nothing does, reply briefly.",
        blocks.join("\n\n")
    )
}

/// One pull request's news, as [`message`] and a paused bug's held items
/// (`crate::hive_pause`) have it.
fn block(w: &Watched<'_>, news: &[News]) -> String {
    let crew = match w
        .crew
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        Some(title) => format!("\"{title}\" ({})", short(&w.crew.id)),
        None => short(&w.crew.id).to_owned(),
    };
    let pull_request = match &w.link.summary {
        Some(summary) => format!(
            "#{} \"{}\", {}",
            summary.number,
            summary.title.trim(),
            w.link.url
        ),
        None => w.link.url.clone(),
    };
    let mut block = format!(
        "Crew session {crew}, chat {}, pull request {pull_request}:",
        w.crew.id
    );
    for item in news {
        block.push_str("\n- ");
        block.push_str(&line(item, &w.link.url));
    }
    block
}

/// What held news is known by (`crate::hive_pause`): its pull request and
/// what the bug was told before it, which a restart before the telling was
/// saved finds the same.
fn held_key(url: &str, told: Option<&Told>) -> String {
    let told = told
        .and_then(|told| serde_json::to_string(told).ok())
        .unwrap_or_default();
    format!("news\n{url}\n{told}")
}

#[cfg(test)]
#[path = "hive_wake_tests.rs"]
mod tests;
