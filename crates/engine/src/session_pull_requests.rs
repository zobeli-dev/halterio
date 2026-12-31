//! Keeps the pull requests attached to this device's sessions current
//! (docs/design/inbox.md, "Pull requests on a session").
//!
//! An agent's `gh pr create` links its pull request as the tool result lands,
//! from the URL it printed. A harness that reports no output, or a create whose
//! URL scrolled away, falls back to asking `gh` what the folder it ran in has
//! open, right after the command succeeds.
//!
//! A sweep then rereads each linked pull request on a cadence that follows how
//! likely it is to change: open and recently touched every minute, quiet ones
//! every five, closed ones every fifteen, merged ones never. Only the device
//! hosting a session reads for it, and a read that changes nothing writes
//! nothing, so idle links cost no sync traffic.
//!
//! A read that finds a pull request newly merged settles its session
//! (docs/design/inbox.md, T3), right away or once nothing holds the session
//! open. Sessions still waiting are held in memory: one the engine forgets in a
//! restart just stays open.
//!
//! A link whose "Fix failing checks" switch is on (IM4) is read with its head
//! commit and checks in the same call, and handed to [`AutoFixCi`] after each
//! sweep. So is a link of a crew session whose bug lives here (the Hive, H4):
//! its read lands in [`HiveWake`], which tells the bug what changed.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::StreamExt;
use halterio_proto::session_pull_requests::{
    PullRequestLinkSource, SessionPullRequest, create_commands, created_by, created_in,
};
use halterio_proto::view::display_status;
use halterio_proto::{
    ChangeRequestState, ChangeRequestSummary, Chat, ChatIndicator, Session,
    SidebarPreferencesState,
};
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::auto_fix_ci::AutoFixCi;
use crate::hive_wake::HiveWake;
use crate::source_control::GitHubCli;
use crate::workspace_host::WorkspaceHost;

const SWEEP_INTERVAL: Duration = Duration::from_secs(60);
/// A pull request nobody touched for this long is read on the quiet cadence.
const QUIET_AFTER: Duration = Duration::from_secs(30 * 60);
const QUIET_INTERVAL: Duration = Duration::from_secs(5 * 60);
const CLOSED_INTERVAL: Duration = Duration::from_secs(15 * 60);
const FAILURE_BACKOFF: Duration = Duration::from_secs(5 * 60);
const SWEEP_CONCURRENCY: usize = 4;
/// A read lands just after the tick that asked for it, so the next tick comes a
/// little under an interval later. Without this, that tick skips it and a
/// one-minute link waits two.
const SWEEP_SLACK: Duration = Duration::from_secs(5);

/// When to read a link next, given how long ago it was last read. `None` once
/// nothing can change: a merge is final.
fn read_interval(
    summary: Option<&ChangeRequestSummary>,
    updated_ago: Option<Duration>,
) -> Option<Duration> {
    match summary.map(|summary| summary.state) {
        None => Some(Duration::ZERO),
        Some(ChangeRequestState::Merged) => None,
        Some(ChangeRequestState::Closed) => Some(CLOSED_INTERVAL),
        Some(ChangeRequestState::Open) => Some(match updated_ago {
            Some(ago) if ago >= QUIET_AFTER => QUIET_INTERVAL,
            _ => SWEEP_INTERVAL,
        }),
    }
}

/// The state that decides when `linked`, all one URL, is next read. One still
/// unread needs a read whatever the others know, even a merge.
fn known_summary(linked: &[SessionPullRequest]) -> Option<&ChangeRequestSummary> {
    if linked.iter().any(|link| link.summary.is_none()) {
        return None;
    }
    linked.first()?.summary.as_ref()
}

/// The links to read for sessions this device hosts, one entry per URL.
fn hosted_links(
    links: &[SessionPullRequest],
    hosted: &HashSet<&str>,
) -> HashMap<String, Vec<SessionPullRequest>> {
    let mut by_url: HashMap<String, Vec<SessionPullRequest>> = HashMap::new();
    for link in links {
        if link.is_visible() && hosted.contains(link.session_id.as_str()) {
            by_url.entry(link.url.clone()).or_default().push(link.clone());
        }
    }
    by_url
}

/// What became of a session whose pull request merged.
#[derive(Debug, PartialEq, Eq)]
enum AfterMerge {
    Settle,
    /// Still working or needing the person, or another of its pull requests
    /// isn't finished. Asked again on the next sweep.
    Wait,
    /// Stays open: the switch is off, the person keeps it in view (pinned or
    /// snoozed, as for T4), the merged link was unlinked, or the session is a
    /// bug in the Hive, which never settles.
    Leave,
}

fn after_merge(
    chat: &Chat,
    live: Option<&Session>,
    preferences: &SidebarPreferencesState,
    now: DateTime<Utc>,
) -> AfterMerge {
    let links: Vec<&SessionPullRequest> = preferences
        .pull_requests
        .iter()
        .filter(|link| link.session_id == chat.id && link.is_visible())
        .collect();
    if preferences.keeps_open(&chat.id, now)
        || halterio_proto::hive::bug(&preferences.hive, &chat.id).is_some()
        || !preferences.settle.settles_on_merge(&chat.id)
        || !links.iter().any(|link| link.is_merged())
    {
        return AfterMerge::Leave;
    }
    let unfinished = links
        .iter()
        .any(|link| link.summary.is_none() || link.is_open());
    let busy = matches!(
        display_status(chat, live, now),
        ChatIndicator::Working | ChatIndicator::AwaitingInput | ChatIndicator::Errored
    );
    if unfinished || busy {
        AfterMerge::Wait
    } else {
        AfterMerge::Settle
    }
}

#[derive(Clone, Copy)]
struct LastRead {
    at: Instant,
    updated_at: Option<DateTime<Utc>>,
    failed: bool,
}

impl LastRead {
    fn due(&self, summary: Option<&ChangeRequestSummary>, now: Instant) -> bool {
        let wait = if self.failed {
            Some(FAILURE_BACKOFF)
        } else {
            let updated_ago = self
                .updated_at
                .and_then(|at| (Utc::now() - at).to_std().ok());
            read_interval(summary, updated_ago)
        };
        wait.is_some_and(|wait| now.duration_since(self.at) + SWEEP_SLACK >= wait)
    }
}

/// What one sweep leaves for the next.
#[derive(Default)]
pub(crate) struct SweepMemory {
    reads: HashMap<String, LastRead>,
    /// Sessions a merge settles once [`after_merge`] says so.
    merged: HashSet<String>,
    /// Whether the links have been swept since the engine started.
    swept: bool,
    /// Pull requests whose auto-fix decision waits for a fresh read.
    auto_fix_reads: HashSet<String>,
}

#[derive(Clone)]
pub struct SessionPullRequests {
    workspace: WorkspaceHost,
    github: GitHubCli,
    /// The sessions' live status.
    sessions: watch::Receiver<Vec<Session>>,
    /// Asks sessions to fix their failing checks (IM4).
    auto_fix: Option<AutoFixCi>,
    /// Tells bugs about their crew's pull requests (H4).
    hive_wake: Option<HiveWake>,
    shutdown: CancellationToken,
}

impl SessionPullRequests {
    pub fn start(
        workspace: WorkspaceHost,
        github: GitHubCli,
        sessions: watch::Receiver<Vec<Session>>,
        device_id: &str,
        auto_fix: Option<AutoFixCi>,
        hive_wake: Option<HiveWake>,
    ) -> Self {
        let service = Self {
            workspace,
            github,
            sessions,
            auto_fix,
            hive_wake,
            shutdown: CancellationToken::new(),
        };
        tokio::spawn(service.clone().sweep(device_id.to_owned()));
        service
    }

    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }

    /// A service with no sweep running: a test sweeps it with
    /// [`Self::sweep_once`] (the Hive's pull request news, `hive_wake`).
    #[cfg(test)]
    pub(crate) fn unstarted(
        workspace: WorkspaceHost,
        github: GitHubCli,
        sessions: watch::Receiver<Vec<Session>>,
        hive_wake: Option<HiveWake>,
    ) -> Self {
        Self {
            workspace,
            github,
            sessions,
            auto_fix: None,
            hive_wake,
            shutdown: CancellationToken::new(),
        }
    }

    /// Forget when each pull request was read, so the next sweep reads them
    /// all again.
    #[cfg(test)]
    pub(crate) fn forget_reads(memory: &mut SweepMemory) {
        memory.reads.clear();
    }

    /// A shell command of `chat_id`'s finished without an error.
    pub fn note_command(&self, chat_id: &str, cwd: &str, command: &str, output: Option<&str>) {
        let creates = create_commands(command);
        if creates == 0 {
            return;
        }
        let created = created_by(command, output.unwrap_or_default());
        if !created.is_empty() {
            for pull_request in created {
                self.link(chat_id, &pull_request.url);
            }
            return;
        }
        let Some(folder) = created_in(command, cwd).filter(|_| creates == 1) else {
            return;
        };
        let (service, chat_id) = (self.clone(), chat_id.to_owned());
        tokio::spawn(async move {
            match service.github.checkout_pull_request(&folder).await {
                Ok((summary, _)) => service.link(&chat_id, &summary.url),
                Err(error) => {
                    tracing::debug!(chat = %chat_id, ?error, "created pull request not found")
                }
            }
        });
    }

    /// A shell command of `chat_id`'s failed, perhaps after its create: `gh pr
    /// checks` fails while checks run. Only what it printed counts, because
    /// asking `gh` here could find a pull request it didn't create.
    pub fn note_failed_command(&self, chat_id: &str, command: &str, output: Option<&str>) {
        for pull_request in created_by(command, output.unwrap_or_default()) {
            self.link(chat_id, &pull_request.url);
        }
    }

    fn link(&self, chat_id: &str, url: &str) {
        let source = PullRequestLinkSource::Created;
        if let Err(error) = self.workspace.link_pull_request(chat_id, url, source) {
            tracing::warn!(chat = %chat_id, %error, "pull request link failed");
        }
    }

    async fn sweep(self, device_id: String) {
        let mut memory = SweepMemory::default();
        let mut preferences = self.workspace.watch_sidebar_preferences();
        let mut tick = tokio::time::interval(SWEEP_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            // A `gh` read can outlast shutdown; its result mustn't land after
            // the engine has flushed.
            tokio::select! {
                () = self.shutdown.cancelled() => return,
                () = self.sweep_once(&device_id, &mut memory) => {}
            }
            tokio::select! {
                () = self.shutdown.cancelled() => return,
                _ = tick.tick() => {}
                // A new link shows its state at once, not on the next tick.
                changed = preferences.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
        }
    }

    pub(crate) async fn sweep_once(&self, device_id: &str, memory: &mut SweepMemory) {
        let preferences = self.workspace.sidebar_preferences_snapshot();
        let links = preferences.pull_requests.clone();
        if links.is_empty() {
            return;
        }
        let chats = self.workspace.watch_chats().borrow().clone();
        let hosted: HashSet<&str> = chats
            .iter()
            .filter(|chat| chat.device_id == device_id && !chat.archived)
            .map(|chat| chat.id.as_str())
            .collect();
        let by_url = hosted_links(&links, &hosted);
        memory.reads.retain(|url, _| by_url.contains_key(url));
        let now = Instant::now();
        // A held boot (`boot_hold`) reads states and tells no session.
        let held = self.workspace.boot_hold().held();
        // Auto-fix (IM4): which reads carry the checks, and which it needs now.
        let carries: HashSet<&str> = by_url
            .iter()
            .filter(|_| !held)
            .filter(|(_, linked)| AutoFixCi::watches(&preferences, linked))
            .map(|(url, _)| url.as_str())
            .collect();
        // The Hive (H4): crew pull requests whose bug lives here carry them too.
        let hive_carries: HashSet<&str> = by_url
            .iter()
            .filter(|_| self.hive_wake.is_some() && !held)
            .filter(|(_, linked)| HiveWake::watches(&preferences, &chats, &hosted, linked))
            .map(|(url, _)| url.as_str())
            .collect();
        let wanted = |url: &str| {
            let auto_fix = self.auto_fix.as_ref();
            let needs = memory.auto_fix_reads.contains(url)
                || auto_fix.is_some_and(|auto_fix| !auto_fix.has_read(url));
            auto_fix.is_some()
                && carries.contains(url)
                && needs
                && memory.reads.get(url).is_none_or(|read| !read.failed)
        };
        let due: Vec<(String, bool)> = by_url
            .iter()
            .filter(|(url, linked)| {
                let summary = known_summary(linked);
                wanted(url)
                    || match memory.reads.get(*url) {
                        Some(read) => read.due(summary, now),
                        None => read_interval(summary, None).is_some(),
                    }
            })
            .map(|(url, _)| {
                let checks = (self.auto_fix.is_some() && carries.contains(url.as_str()))
                    || hive_carries.contains(url.as_str());
                (url.clone(), checks)
            })
            .collect();
        let results: Vec<_> = futures::stream::iter(due)
            .map(|(url, checks)| {
                let github = self.github.clone();
                async move {
                    let result = if checks {
                        github
                            .pull_request_ci(&url)
                            .await
                            .map(|(summary, updated_at, ci)| (summary, updated_at, Some(ci)))
                    } else {
                        github
                            .pull_request_status(&url)
                            .await
                            .map(|(summary, updated_at)| (summary, updated_at, None))
                    };
                    (url, result)
                }
            })
            .buffer_unordered(SWEEP_CONCURRENCY)
            .collect()
            .await;
        for (url, result) in results {
            let (updated_at, failed) = match result {
                Ok((summary, updated_at, ci)) => {
                    self.land_read(memory, &by_url[&url], &summary);
                    if let (Some(hive_wake), Some(Some(ci))) = (&self.hive_wake, &ci) {
                        hive_wake.note_read(&url, ci);
                    }
                    if let Some(auto_fix) = &self.auto_fix
                        && let Some(ci) = ci.filter(|_| carries.contains(url.as_str()))
                    {
                        auto_fix.note_read(&url, &summary, ci);
                    }
                    (Some(updated_at), false)
                }
                Err(error) => {
                    tracing::debug!(%url, ?error, "pull request read failed");
                    let updated_at = memory.reads.get(&url).and_then(|read| read.updated_at);
                    (updated_at, true)
                }
            };
            memory.reads.insert(
                url,
                LastRead {
                    at: Instant::now(),
                    updated_at,
                    failed,
                },
            );
        }
        memory.swept = true;
        memory.merged.retain(|id| hosted.contains(id.as_str()));
        self.settle_merged(&chats, &mut memory.merged);
        if let Some(auto_fix) = self.auto_fix.as_ref().filter(|_| !held) {
            auto_fix.retain(&by_url.keys().map(String::as_str).collect());
            let sessions = self.sessions.borrow().clone();
            memory.auto_fix_reads = auto_fix.review(&chats, &hosted, &sessions);
        }
        if let Some(hive_wake) = self.hive_wake.as_ref().filter(|_| !held) {
            let sessions = self.sessions.borrow().clone();
            hive_wake.review(&chats, &hosted, &sessions, Instant::now());
        }
    }

    /// Save a read of the pull request all of `linked` point at, and note the
    /// sessions it finds newly merged. Only a state read before counts: a
    /// person linking a merged pull request is still working. And a link with
    /// no read this run, past the first sweep, is a settled session reopened,
    /// whose merge happened while it was settled.
    fn land_read(
        &self,
        memory: &mut SweepMemory,
        linked: &[SessionPullRequest],
        summary: &ChangeRequestSummary,
    ) {
        let read_before = linked
            .first()
            .is_some_and(|link| memory.reads.contains_key(&link.url));
        if summary.state == ChangeRequestState::Merged && (read_before || !memory.swept) {
            let newly_merged = linked
                .iter()
                .filter(|link| link.summary.is_some() && !link.is_merged());
            memory
                .merged
                .extend(newly_merged.map(|link| link.session_id.clone()));
        }
        self.save(linked, summary);
    }

    fn settle_merged(&self, chats: &[Chat], merged: &mut HashSet<String>) {
        if merged.is_empty() {
            return;
        }
        let preferences = self.workspace.sidebar_preferences_snapshot();
        let sessions = self.sessions.borrow().clone();
        let now = Utc::now();
        merged.retain(|id| {
            let Some(chat) = chats.iter().find(|chat| chat.id == *id) else {
                return false;
            };
            let live = sessions.iter().find(|session| session.chat_id == *id);
            match after_merge(chat, live, &preferences, now) {
                AfterMerge::Wait => true,
                AfterMerge::Leave => false,
                AfterMerge::Settle => {
                    if let Err(error) = self.workspace.set_chat_archived(id, true) {
                        tracing::warn!(chat = %id, %error, "settling a merged session failed");
                    }
                    false
                }
            }
        });
    }

    fn save(&self, linked: &[SessionPullRequest], summary: &ChangeRequestSummary) {
        for link in linked.iter().filter(|link| link.summary.as_ref() != Some(summary)) {
            if let Err(error) =
                self.workspace
                    .set_pull_request_summary(&link.session_id, &link.url, summary)
            {
                tracing::warn!(chat = %link.session_id, %error, "pull request save failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::SessionStatus;

    fn summary(state: ChangeRequestState) -> ChangeRequestSummary {
        ChangeRequestSummary {
            provider: "github".into(),
            number: 12,
            title: "t".into(),
            url: "https://github.com/acme/app/pull/12".into(),
            state,
            base_ref: "main".into(),
            head_ref: "b".into(),
        }
    }

    #[test]
    fn the_cadence_follows_how_likely_a_pull_request_is_to_change() {
        use ChangeRequestState::{Closed, Merged, Open};
        assert_eq!(read_interval(None, None), Some(Duration::ZERO));
        let open = summary(Open);
        assert_eq!(read_interval(Some(&open), None), Some(SWEEP_INTERVAL));
        assert_eq!(
            read_interval(Some(&open), Some(QUIET_AFTER - Duration::from_secs(1))),
            Some(SWEEP_INTERVAL)
        );
        assert_eq!(read_interval(Some(&open), Some(QUIET_AFTER)), Some(QUIET_INTERVAL));
        assert_eq!(read_interval(Some(&summary(Closed)), None), Some(CLOSED_INTERVAL));
        assert_eq!(read_interval(Some(&summary(Merged)), None), None);
    }

    #[test]
    fn only_visible_links_of_hosted_sessions_are_read_once_per_url() {
        let link = |session: &str, number: u64, source| SessionPullRequest {
            session_id: session.into(),
            url: format!("https://github.com/acme/app/pull/{number}"),
            source,
            linked_at_ms: 1,
            summary: None,
        };
        let links = [
            link("mine", 1, PullRequestLinkSource::Created),
            link("also-mine", 1, PullRequestLinkSource::Agent),
            link("mine", 2, PullRequestLinkSource::Dismissed),
            link("theirs", 3, PullRequestLinkSource::Created),
        ];
        let hosted = HashSet::from(["mine", "also-mine"]);
        let by_url = hosted_links(&links, &hosted);
        assert_eq!(by_url.len(), 1);
        assert_eq!(by_url["https://github.com/acme/app/pull/1"].len(), 2);
    }

    #[test]
    fn a_session_linking_a_merged_pull_request_still_gets_its_state() {
        let link = |session: &str, summary| SessionPullRequest {
            session_id: session.into(),
            url: "https://github.com/acme/app/pull/12".into(),
            source: PullRequestLinkSource::Agent,
            linked_at_ms: 1,
            summary,
        };
        let merged = summary(ChangeRequestState::Merged);
        let read = link("a", Some(merged.clone()));
        assert_eq!(known_summary(&[read.clone()]), Some(&merged));
        assert_eq!(read_interval(known_summary(&[read.clone()]), None), None);
        let unread = link("b", None);
        assert_eq!(known_summary(&[read.clone(), unread.clone()]), None);
        assert_eq!(known_summary(&[unread, read]), None);
    }

    #[test]
    fn a_failed_read_waits_for_the_backoff_even_on_an_unread_link() {
        let now = Instant::now();
        let failed = LastRead {
            at: now,
            updated_at: None,
            failed: true,
        };
        assert!(!failed.due(None, now + Duration::from_secs(60)));
        assert!(failed.due(None, now + FAILURE_BACKOFF));
    }

    #[test]
    fn a_read_just_after_a_tick_is_due_on_the_next_one() {
        let now = Instant::now();
        let read = LastRead {
            at: now,
            updated_at: Some(Utc::now()),
            failed: false,
        };
        let open = summary(ChangeRequestState::Open);
        assert!(read.due(Some(&open), now + SWEEP_INTERVAL - Duration::from_secs(2)));
        assert!(!read.due(Some(&open), now + Duration::from_secs(30)));
    }

    const URL: &str = "https://github.com/acme/app/pull/12";

    fn chat(id: &str) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": "d", "title": "t", "archived": false,
            "createdAt": "2026-10-30T00:00:00Z",
        }))
        .unwrap()
    }

    fn live(status: SessionStatus) -> Session {
        Session {
            last_turn_outcome: None,
            terminal_activity: None,
            last_completed_turn: None,
            chat_id: "c".into(),
            device_id: "d".into(),
            status,
            started_at: None,
            updated_at: Utc::now(),
            running_subagents: 0,
            open_dialogs: Vec::new(),
        }
    }

    fn linked(number: u64, state: Option<ChangeRequestState>) -> SessionPullRequest {
        SessionPullRequest {
            session_id: "c".into(),
            url: format!("https://github.com/acme/app/pull/{number}"),
            source: PullRequestLinkSource::Created,
            linked_at_ms: 1,
            summary: state.map(summary),
        }
    }

    fn preferences(links: Vec<SessionPullRequest>) -> SidebarPreferencesState {
        SidebarPreferencesState {
            pull_requests: links,
            ..Default::default()
        }
    }

    #[test]
    fn a_merged_session_settles_once_nothing_holds_it_open() {
        use ChangeRequestState::{Closed, Merged, Open};
        let (chat, now) = (chat("c"), Utc::now());
        let merged = preferences(vec![linked(1, Some(Merged))]);
        assert_eq!(after_merge(&chat, None, &merged, now), AfterMerge::Settle);
        let idle = live(SessionStatus::Idle);
        assert_eq!(after_merge(&chat, Some(&idle), &merged, now), AfterMerge::Settle);

        for status in [
            SessionStatus::Working,
            SessionStatus::AwaitingInput,
        ] {
            let session = live(status);
            assert_eq!(after_merge(&chat, Some(&session), &merged, now), AfterMerge::Wait);
            // A crashed run's status goes stale; it doesn't hold the session.
            let later = now + chrono::Duration::hours(1);
            assert_eq!(after_merge(&chat, Some(&session), &merged, later), AfterMerge::Settle);
        }

        // One pull request of a stack merging leaves the session up.
        let stack = |state| preferences(vec![linked(1, Some(Merged)), linked(2, state)]);
        assert_eq!(after_merge(&chat, None, &stack(Some(Open)), now), AfterMerge::Wait);
        assert_eq!(after_merge(&chat, None, &stack(None), now), AfterMerge::Wait);
        assert_eq!(after_merge(&chat, None, &stack(Some(Closed)), now), AfterMerge::Settle);
        assert_eq!(after_merge(&chat, None, &stack(Some(Merged)), now), AfterMerge::Settle);
    }

    #[test]
    fn a_bug_in_the_hive_stays_when_its_pull_request_merges() {
        let (chat, now) = (chat("c"), Utc::now());
        let mut state = preferences(vec![linked(1, Some(ChangeRequestState::Merged))]);
        state.hive = vec![
            serde_json::from_value(serde_json::json!({
                "sessionId": "c", "species": "bee", "createdAt": now,
            }))
            .unwrap(),
        ];
        assert_eq!(after_merge(&chat, None, &state, now), AfterMerge::Leave);
    }

    #[test]
    fn the_person_can_keep_a_merged_session() {
        use ChangeRequestState::{Merged, Open};
        let (chat, now) = (chat("c"), Utc::now());
        let mut state = preferences(vec![linked(1, Some(Merged))]);

        state.pinned_session_ids = vec!["c".into()];
        assert_eq!(after_merge(&chat, None, &state, now), AfterMerge::Leave);
        state.pinned_session_ids.clear();

        let until_ms = now.timestamp_millis() + 60_000;
        state.snoozes = vec![halterio_proto::snooze::SidebarSnooze {
            session_id: "c".into(),
            until_ms,
        }];
        assert_eq!(after_merge(&chat, None, &state, now), AfterMerge::Leave);
        // A snooze that ran out no longer keeps it.
        let later = now + chrono::Duration::minutes(2);
        assert_eq!(after_merge(&chat, None, &state, later), AfterMerge::Settle);
        state.snoozes.clear();

        state.settle.on_merge = false;
        assert_eq!(after_merge(&chat, None, &state, now), AfterMerge::Leave);
        state.settle.sessions = vec![halterio_proto::settle::SessionSettle {
            session_id: "c".into(),
            on_merge: true,
        }];
        assert_eq!(after_merge(&chat, None, &state, now), AfterMerge::Settle);

        // Unlinked after the merge, and the rest are still open.
        let mut unlinked = linked(1, Some(Merged));
        unlinked.source = PullRequestLinkSource::Dismissed;
        let open = preferences(vec![unlinked, linked(2, Some(Open))]);
        assert_eq!(after_merge(&chat, None, &open, now), AfterMerge::Leave);
    }

    /// A service over a real registry, with no `gh` behind it and no sweep
    /// running: tests land the reads themselves.
    fn service(dir: &std::path::Path) -> (SessionPullRequests, watch::Sender<Vec<Session>>) {
        let workspace = WorkspaceHost::open(
            std::sync::Arc::new(halterio_sync::DocsStore::open(dir).unwrap()),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "d".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace
            .create_chat("c", None, Some("d"), None, Some("/tmp".into()))
            .unwrap();
        workspace
            .link_pull_request("c", URL, PullRequestLinkSource::Created)
            .unwrap();
        let (sessions_tx, sessions) = watch::channel(Vec::new());
        let service = SessionPullRequests {
            workspace,
            github: GitHubCli::new(),
            sessions,
            auto_fix: None,
            hive_wake: None,
            shutdown: CancellationToken::new(),
        };
        (service, sessions_tx)
    }

    /// One read of [`URL`], as a sweep lands it, and whether `c` is settled.
    fn read(
        service: &SessionPullRequests,
        memory: &mut SweepMemory,
        state: ChangeRequestState,
    ) -> bool {
        let chats = vec![service.workspace.chat("c").unwrap().unwrap()];
        let links = service.workspace.sidebar_preferences_snapshot().pull_requests;
        service.land_read(memory, &links, &summary(state));
        memory.reads.insert(
            URL.into(),
            LastRead {
                at: Instant::now(),
                updated_at: None,
                failed: false,
            },
        );
        memory.swept = true;
        service.settle_merged(&chats, &mut memory.merged);
        service.workspace.chat("c").unwrap().unwrap().archived
    }

    #[tokio::test]
    async fn only_a_merge_seen_happening_settles_the_session() {
        use ChangeRequestState::{Merged, Open};
        let dir = tempfile::tempdir().unwrap();
        let (service, _sessions) = service(dir.path());
        let mut memory = SweepMemory::default();
        assert!(!read(&service, &mut memory, Open));
        assert!(read(&service, &mut memory, Merged));

        // Reopening it by hand sticks: the merge has been spent.
        service.workspace.set_chat_archived("c", false).unwrap();
        assert!(!read(&service, &mut memory, Merged));
    }

    #[tokio::test]
    async fn a_pull_request_merged_before_the_link_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (service, _sessions) = service(dir.path());
        let mut memory = SweepMemory::default();
        assert!(!read(&service, &mut memory, ChangeRequestState::Merged));
        assert!(memory.merged.is_empty());
    }

    #[tokio::test]
    async fn a_merge_while_the_engine_was_down_settles_on_the_first_sweep() {
        use ChangeRequestState::{Merged, Open};
        let dir = tempfile::tempdir().unwrap();
        let (service, _sessions) = service(dir.path());
        assert!(!read(&service, &mut SweepMemory::default(), Open));
        assert!(read(&service, &mut SweepMemory::default(), Merged));
    }

    #[tokio::test]
    async fn a_session_reopened_after_settling_keeps_its_old_merge_quiet() {
        use ChangeRequestState::{Merged, Open};
        let dir = tempfile::tempdir().unwrap();
        let (service, _sessions) = service(dir.path());
        let mut memory = SweepMemory::default();
        assert!(!read(&service, &mut memory, Open));
        // Settled by hand, so its link wasn't read and left the reads; the pull
        // request merged in the meantime.
        memory.reads.clear();
        assert!(!read(&service, &mut memory, Merged));
        assert!(memory.merged.is_empty());
    }

    #[tokio::test]
    async fn a_running_turn_holds_the_settle_until_it_ends() {
        use ChangeRequestState::{Merged, Open};
        let dir = tempfile::tempdir().unwrap();
        let (service, sessions) = service(dir.path());
        let mut memory = SweepMemory::default();
        assert!(!read(&service, &mut memory, Open));
        sessions.send_replace(vec![live(SessionStatus::Working)]);
        assert!(!read(&service, &mut memory, Merged));
        assert_eq!(memory.merged, HashSet::from(["c".to_owned()]));

        sessions.send_replace(vec![live(SessionStatus::Idle)]);
        let chats = vec![service.workspace.chat("c").unwrap().unwrap()];
        service.settle_merged(&chats, &mut memory.merged);
        assert!(memory.merged.is_empty());
        assert!(service.workspace.chat("c").unwrap().unwrap().archived);
    }

    #[tokio::test]
    async fn the_switch_decides_at_settling_time() {
        use ChangeRequestState::{Merged, Open};
        let dir = tempfile::tempdir().unwrap();
        let (service, _sessions) = service(dir.path());
        let mut memory = SweepMemory::default();
        assert!(!read(&service, &mut memory, Open));
        service.workspace.set_chat_settle_on_merge("c", false).unwrap();
        assert!(!read(&service, &mut memory, Merged));
        assert!(memory.merged.is_empty());
    }
}
