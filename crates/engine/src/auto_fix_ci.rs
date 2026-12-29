//! Auto-fix CI on a session's own pull request (docs/IMPROVEMENTS.md, IM4).
//!
//! The session pull request sweep (`session_pull_requests`) reads each linked
//! pull request with one `gh` call; for a link whose "Fix failing checks"
//! switch is on, that call also carries the head commit and its checks
//! ([`crate::source_control::GitHubCli::pull_request_ci`]), and lands here.
//! On every sweep [`AutoFixCi::review`] then runs the state machine
//! ([`halterio_proto::auto_fix_ci::next`]) for each open pull request of a
//! session this device hosts, with the latest read and the session's state,
//! and does what it says: save the progress, and send the session its
//! request once the checks have all failed on a commit it hasn't asked about
//! and the session is free.
//!
//! The progress lives in the synced registry, so it survives a restart and
//! every device's session card shows it. A request is saved as `Sending`
//! (and the registry flushed) before it goes out; finding `Sending` later
//! means the engine stopped mid-send, and the run pauses rather than ask
//! twice.
//!
//! It never merges, never changes the session's permission mode, and reads
//! no more than the sweep already does: the latest read of each pull request
//! is kept between sweeps, so a session going idle is noticed without
//! another `gh` call.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use halterio_doc::SessionCommandPayload;
use halterio_proto::auto_fix_ci::{
    Checks, FailedCheck, Observation, SessionNow, TurnEnd, failed_checks, next, paused, request,
    sent,
};
use halterio_proto::change_request_assessment::valid_head_oid;
use halterio_proto::limit_resume::LimitWaitState;
use halterio_proto::session_pull_requests::SessionPullRequest;
use halterio_proto::view::{Indicator, effective_indicator};
use halterio_proto::{
    ChangeRequestCheck, ChangeRequestState, ChangeRequestSummary, Chat, DoneStatus, RunRequest,
    SandboxLevel, Session, SidebarPreferencesState,
};

use crate::DocHost;
use crate::workspace_host::WorkspaceHost;

/// A pull request's head commit and the checks on it.
#[derive(Clone, Debug, PartialEq)]
pub struct PullRequestCi {
    pub head: String,
    pub checks: Vec<ChangeRequestCheck>,
    /// GitHub's review decision (`APPROVED`, `CHANGES_REQUESTED`,
    /// `REVIEW_REQUIRED`), read in the same call for the Hive (H4,
    /// `crate::hive_wake`). Empty when there is none.
    pub review_decision: String,
}

impl PullRequestCi {
    /// From `gh pr view --json headRefOid,statusCheckRollup`, nulls removed.
    pub(crate) fn from_view(view: &serde_json::Value) -> Option<Self> {
        let head = view
            .get("headRefOid")?
            .as_str()
            .filter(|head| valid_head_oid(head))?;
        let checks = view
            .get("statusCheckRollup")
            .and_then(|checks| serde_json::from_value(checks.clone()).ok())
            .unwrap_or_default();
        let review_decision = view
            .get("reviewDecision")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_ascii_uppercase();
        Some(Self {
            head: head.to_ascii_lowercase(),
            checks,
            review_decision,
        })
    }
}

/// How requests reach a session. A trait so tests can stand in for the
/// session docs.
pub trait FixRequests: Send + Sync {
    /// Whether messages wait in the session's queue.
    fn queued(&self, chat_id: &str) -> bool;
    /// Start a turn in `chat` with `text`.
    fn send(&self, chat: &Chat, text: &str) -> Result<(), String>;
    /// Whether a switch another device turned on counts here ("Allow
    /// older Halterio apps" on, RC-3). Off: only one this engine turned on.
    fn trusts_synced_switches(&self) -> bool {
        true
    }
}

/// Requests through the session docs, as `parent_wake` sends its reports.
pub struct DocHostRequests {
    pub doc_host: DocHost,
    pub workspace: WorkspaceHost,
}

impl FixRequests for DocHostRequests {
    fn queued(&self, chat_id: &str) -> bool {
        self.doc_host
            .open(chat_id)
            .ok()
            .and_then(|handle| handle.doc().read_queue().ok())
            .is_some_and(|queue| !queue.is_empty())
    }

    fn send(&self, chat: &Chat, text: &str) -> Result<(), String> {
        self.send_as(chat, text, &uuid::Uuid::new_v4().to_string())
    }

    fn trusts_synced_switches(&self) -> bool {
        self.doc_host
            .row_gate()
            .is_none_or(|gate| gate.allow_older_apps())
    }
}

impl DocHostRequests {
    /// [`FixRequests::send`] with the Run's message id chosen by the caller,
    /// so it can look for it in the session's commands later (H11,
    /// `crate::hive_pause`).
    pub fn send_as(&self, chat: &Chat, text: &str, message_id: &str) -> Result<(), String> {
        let config = chat.config.clone();
        let cwd = chat
            .cwd
            .clone()
            .or_else(|| {
                chat.space_id
                    .as_deref()
                    .and_then(|space| self.workspace.space(space).ok().flatten())
                    .map(|space| space.path)
            })
            .ok_or("the session has no folder")?;
        // The session's own permission mode: one that asks still asks.
        let mut request = RunRequest {
            account: None,
            prompt: text.to_owned(),
            harness: config.as_ref().map(|c| c.harness),
            model: config.as_ref().and_then(|c| c.model.clone()),
            reasoning: config.as_ref().and_then(|c| c.reasoning),
            model_options: config
                .as_ref()
                .map(|c| c.model_options.clone())
                .unwrap_or_default(),
            cwd,
            sandbox: config
                .as_ref()
                .map(|c| c.sandbox)
                .unwrap_or(SandboxLevel::WorkspaceWrite),
            auto_approve: false,
            resume: None,
            attachments: Vec::new(),
            worktree: None,
            mcp: None,
            env: Default::default(),
        };
        // The row is synced; held to what this host allows (RC-3).
        self.doc_host
            .guard_row_request(&chat.id, chat.space_id.as_deref(), &mut request)?;
        self.doc_host
            .queue_command(
                &chat.id,
                SessionCommandPayload::Run {
                    request,
                    message_id: message_id.to_owned(),
                },
            )
            .map(drop)
            .map_err(|error| error.to_string())
    }
}

/// The latest read of one pull request.
#[derive(Clone, Debug)]
struct Seen {
    observation: Observation,
    failed: Vec<FailedCheck>,
    branch: String,
}

#[derive(Clone)]
pub struct AutoFixCi {
    workspace: WorkspaceHost,
    requests: Arc<dyn FixRequests>,
    /// By URL; kept between sweeps.
    seen: Arc<Mutex<HashMap<String, Seen>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl AutoFixCi {
    pub fn new(workspace: WorkspaceHost, requests: Arc<dyn FixRequests>) -> Self {
        Self {
            workspace,
            requests,
            seen: Default::default(),
        }
    }

    /// Whether the read of the pull request all of `linked` point at should
    /// carry its checks: any of them has the switch on and is open, or isn't
    /// read yet.
    pub fn watches(preferences: &SidebarPreferencesState, linked: &[SessionPullRequest]) -> bool {
        linked.iter().any(|link| {
            preferences.auto_fix_ci.is_on(link)
                && link
                    .summary
                    .as_ref()
                    .is_none_or(|summary| summary.state == ChangeRequestState::Open)
        })
    }

    /// A read of `url` with its checks landed. `ci` is `None` when GitHub gave
    /// no head commit; an older read is then no use either.
    pub fn note_read(&self, url: &str, summary: &ChangeRequestSummary, ci: Option<PullRequestCi>) {
        let mut seen = lock(&self.seen);
        match ci {
            Some(ci) => {
                seen.insert(
                    url.to_owned(),
                    Seen {
                        observation: Observation {
                            head: ci.head,
                            checks: Checks::of(&ci.checks),
                            read_at_ms: Utc::now().timestamp_millis(),
                        },
                        failed: failed_checks(&ci.checks),
                        branch: summary.head_ref.clone(),
                    },
                );
            }
            None => {
                seen.remove(url);
            }
        }
    }

    /// Whether a read of `url` with its checks is at hand.
    pub fn has_read(&self, url: &str) -> bool {
        lock(&self.seen).contains_key(url)
    }

    /// Forget reads of pull requests no longer swept.
    pub fn retain(&self, urls: &HashSet<&str>) {
        lock(&self.seen).retain(|url, _| urls.contains(url.as_str()));
    }

    /// Decide for every open pull request of a session in `hosted` whose
    /// switch is on. Returns the URLs whose next decision needs a fresh read.
    pub fn review(
        &self,
        chats: &[Chat],
        hosted: &HashSet<&str>,
        sessions: &[Session],
    ) -> HashSet<String> {
        let preferences = self.workspace.sidebar_preferences_snapshot();
        let now = Utc::now();
        let mut reads = HashSet::new();
        // H11 with H13: a paused bug and its conversations.
        let paused_leads = crate::hive_threads::paused_leads(&self.workspace);
        for link in &preferences.pull_requests {
            if !link.is_visible() || !link.is_open() || !hosted.contains(link.session_id.as_str()) {
                continue;
            }
            let Some(generation) = preferences.auto_fix_ci.generation(link) else {
                continue;
            };
            if !self.requests.trusts_synced_switches()
                && !self
                    .workspace
                    .turned_on_auto_fix(&preferences.auto_fix_ci, link)
            {
                continue;
            }
            let Some(chat) = chats.iter().find(|chat| chat.id == link.session_id) else {
                continue;
            };
            let saved = preferences
                .auto_fix_ci
                .entry(&link.session_id, &link.url)
                .and_then(|entry| entry.run.clone());
            let seen = lock(&self.seen).get(&link.url).cloned();
            // A paused bug (H11) takes no turn nobody typed: the request
            // waits, as for a busy session, and goes after its resume.
            let paused = paused_leads.contains_key(&chat.id);
            let session = self.session_now(chat, sessions, now, paused);
            let now_ms = now.timestamp_millis();
            let step = next(
                saved.as_ref(),
                generation,
                seen.as_ref().map(|seen| &seen.observation),
                session,
                now_ms,
            );
            if step.read {
                reads.insert(link.url.clone());
            }
            if step.send {
                let seen = seen.expect("a request comes from a read");
                self.send(chat, link, &step.run, &seen, now_ms);
            } else if saved.as_ref() != Some(&step.run)
                && !(saved.is_none()
                    && step.run == halterio_proto::auto_fix_ci::AutoFixRun::fresh(generation))
            {
                self.save(link, &step.run);
            }
        }
        reads
    }

    fn session_now(
        &self,
        chat: &Chat,
        sessions: &[Session],
        now: DateTime<Utc>,
        paused: bool,
    ) -> SessionNow {
        let live = sessions.iter().find(|session| session.chat_id == chat.id);
        let outcome = live.and_then(|session| session.last_turn_outcome.as_ref());
        let limited = outcome
            .and_then(|outcome| outcome.limit)
            .is_some_and(|limit| limit.state == LimitWaitState::Waiting)
            // A turn being retried after a provider error (IM20) hasn't
            // failed yet: its retry's end is what counts.
            || outcome
                .and_then(|outcome| outcome.retry)
                .is_some_and(|retry| retry.state.pending());
        let busy = matches!(
            effective_indicator(live, now),
            Indicator::Working | Indicator::AwaitingInput
        ) || limited
            || paused
            || self.requests.queued(&chat.id);
        SessionNow {
            busy,
            last_turn: outcome.map(|outcome| TurnEnd {
                at_ms: outcome.finished_at.timestamp_millis(),
                ok: outcome.status == DoneStatus::Completed,
            }),
        }
    }

    fn send(
        &self,
        chat: &Chat,
        link: &SessionPullRequest,
        sending: &halterio_proto::auto_fix_ci::AutoFixRun,
        seen: &Seen,
        now_ms: i64,
    ) {
        // Durable before it goes out: a restart that finds it pauses.
        if !self.save(link, sending) {
            return;
        }
        self.workspace.flush();
        let text = request(
            &link.url,
            &seen.branch,
            &seen.observation.head,
            &seen.failed,
            sending.attempts,
        );
        let after = match self.requests.send(chat, &text) {
            Ok(()) => {
                tracing::info!(
                    chat = %chat.id, url = %link.url, attempt = sending.attempts,
                    "asked the session to fix its failing checks"
                );
                sent(sending, now_ms)
            }
            Err(error) => {
                tracing::warn!(chat = %chat.id, url = %link.url, %error, "fix request failed");
                paused(
                    sending,
                    halterio_proto::auto_fix_ci::PauseReason::SendFailed,
                    now_ms,
                )
            }
        };
        self.save(link, &after);
    }

    fn save(
        &self,
        link: &SessionPullRequest,
        run: &halterio_proto::auto_fix_ci::AutoFixRun,
    ) -> bool {
        match self
            .workspace
            .set_pull_request_auto_fix_run(&link.session_id, &link.url, run)
        {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(chat = %link.session_id, %error, "auto-fix progress save failed");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source_control::scripted::ScriptedGh;
    use halterio_proto::auto_fix_ci::{AutoFixPhase, AutoFixStatus, PauseReason};
    use halterio_proto::session_pull_requests::PullRequestLinkSource;
    use halterio_proto::{NativeTurnOutcome, SessionStatus};
    use serde_json::json;

    const URL: &str = "https://github.com/acme/app/pull/12";

    fn head(c: char) -> String {
        c.to_string().repeat(40)
    }

    /// `gh pr view` output for [`URL`] at `head` with these checks.
    fn view(head: &str, checks: serde_json::Value) -> serde_json::Value {
        json!({
            "number": 12, "title": "Add the thing", "url": URL, "state": "OPEN",
            "baseRefName": "main", "headRefName": "feat/thing",
            "updatedAt": "2026-11-14T10:00:00Z", "isCrossRepository": false,
            "headRepositoryOwner": {"login": "acme"},
            "headRefOid": head, "statusCheckRollup": checks,
        })
    }

    fn failing() -> serde_json::Value {
        json!([
            {"__typename": "CheckRun", "name": "lint", "status": "COMPLETED",
             "conclusion": "FAILURE", "detailsUrl": "https://github.com/acme/app/actions/runs/7/job/1"},
            {"__typename": "CheckRun", "name": "test", "status": "COMPLETED",
             "conclusion": "SUCCESS", "detailsUrl": "https://github.com/acme/app/actions/runs/7/job/2"},
            {"__typename": "StatusContext", "context": "deploy/preview", "state": "SUCCESS",
             "targetUrl": null},
        ])
    }

    fn running() -> serde_json::Value {
        json!([
            {"__typename": "CheckRun", "name": "lint", "status": "COMPLETED",
             "conclusion": "FAILURE", "detailsUrl": "https://github.com/acme/app/actions/runs/7/job/1"},
            {"__typename": "CheckRun", "name": "test", "status": "IN_PROGRESS",
             "conclusion": null, "detailsUrl": null},
        ])
    }

    fn passing() -> serde_json::Value {
        json!([{"__typename": "CheckRun", "name": "lint", "status": "COMPLETED",
                "conclusion": "SUCCESS", "detailsUrl": ""}])
    }

    #[derive(Default)]
    struct Requests {
        sent: Mutex<Vec<(String, String)>>,
        queued: Mutex<bool>,
        fail: Mutex<bool>,
    }

    impl FixRequests for Requests {
        fn queued(&self, _: &str) -> bool {
            *lock(&self.queued)
        }

        fn send(&self, chat: &Chat, text: &str) -> Result<(), String> {
            if *lock(&self.fail) {
                return Err("the doc is gone".into());
            }
            lock(&self.sent).push((chat.id.clone(), text.to_owned()));
            Ok(())
        }
    }

    struct Rig {
        workspace: WorkspaceHost,
        gh: ScriptedGh,
        requests: Arc<Requests>,
        auto_fix: AutoFixCi,
        sessions: Vec<Session>,
    }

    fn workspace(dir: &std::path::Path) -> WorkspaceHost {
        WorkspaceHost::open(
            Arc::new(halterio_sync::DocsStore::open(dir).unwrap()),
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
        .unwrap()
    }

    impl Rig {
        fn new(dir: &std::path::Path) -> Self {
            let workspace = workspace(dir);
            workspace
                .create_chat("c", None, Some("d"), None, Some("/tmp".into()))
                .unwrap();
            workspace
                .link_pull_request("c", URL, PullRequestLinkSource::Created)
                .unwrap();
            Self::over(workspace)
        }

        fn over(workspace: WorkspaceHost) -> Self {
            let requests = Arc::new(Requests::default());
            let auto_fix = AutoFixCi::new(workspace.clone(), requests.clone());
            Self {
                workspace,
                gh: ScriptedGh::default(),
                requests,
                auto_fix,
                sessions: Vec::new(),
            }
        }

        fn switch(&self, on: bool) {
            // A new `since` per click, even within one millisecond.
            std::thread::sleep(std::time::Duration::from_millis(2));
            self.workspace
                .set_pull_request_auto_fix("c", URL, on)
                .unwrap();
        }

        /// One sweep: read [`URL`] as the pull request sweep does, land it,
        /// and review.
        async fn sweep(&self) -> HashSet<String> {
            let preferences = self.workspace.sidebar_preferences_snapshot();
            let links = preferences.pull_requests.clone();
            let carries = AutoFixCi::watches(&preferences, &links);
            let (summary, ci) = if carries {
                let (summary, _, ci) = self.gh.cli().pull_request_ci(URL).await.unwrap();
                (summary, ci)
            } else {
                let (summary, _) = self.gh.cli().pull_request_status(URL).await.unwrap();
                (summary, None)
            };
            self.workspace
                .set_pull_request_summary("c", URL, &summary)
                .unwrap();
            if carries {
                self.auto_fix.note_read(URL, &summary, ci);
            }
            let chats = self.workspace.read_chats().unwrap();
            self.auto_fix
                .review(&chats, &HashSet::from(["c"]), &self.sessions)
        }

        fn sent(&self) -> Vec<String> {
            lock(&self.requests.sent)
                .iter()
                .map(|(_, text)| text.clone())
                .collect()
        }

        fn status(&self) -> AutoFixStatus {
            let preferences = self.workspace.sidebar_preferences_snapshot();
            preferences
                .auto_fix_ci
                .status(&preferences.pull_requests[0])
        }

        fn live(&mut self, status: SessionStatus, finished: Option<(DoneStatus, i64)>) {
            self.sessions = vec![Session {
                last_turn_outcome: finished.map(|(status, at_ms)| NativeTurnOutcome {
                    status,
                    finished_at: DateTime::from_timestamp_millis(at_ms).unwrap(),
                    limit: None,
                    retry: None,
                }),
                terminal_activity: None,
                last_completed_turn: None,
                chat_id: "c".into(),
                device_id: "d".into(),
                status,
                started_at: None,
                updated_at: Utc::now(),
                running_subagents: 0,
                open_dialogs: Vec::new(),
            }];
        }

        /// The fix turn ran and ended now.
        fn turn_ended(&mut self, status: DoneStatus) {
            let at = Utc::now().timestamp_millis();
            self.live(SessionStatus::Idle, Some((status, at)));
        }
    }

    #[tokio::test]
    async fn off_it_reads_no_checks_and_asks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let rig = Rig::new(dir.path());
        rig.gh.answer(URL, view(&head('a'), failing()));
        rig.sweep().await;
        assert!(rig.sent().is_empty());
        assert_eq!(rig.status(), AutoFixStatus::Off);
        // The plain read: no checks asked for.
        assert!(
            !rig.gh.calls()[0]
                .iter()
                .any(|arg| arg.contains("statusCheckRollup"))
        );
    }

    #[tokio::test]
    async fn failed_checks_ask_the_session_once_with_their_links() {
        let dir = tempfile::tempdir().unwrap();
        let rig = Rig::new(dir.path());
        rig.switch(true);
        rig.gh.answer(URL, view(&head('a'), failing()));
        rig.sweep().await;
        let sent = rig.sent();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("- lint: https://github.com/acme/app/actions/runs/7/job/1"));
        assert!(!sent[0].contains("- test"));
        assert!(sent[0].contains("`feat/thing`"));
        assert_eq!(rig.status(), AutoFixStatus::Fixing { attempt: 1 });
        // One `gh` call per sweep, with the checks in it.
        let calls = rig.gh.calls();
        assert_eq!(calls.len(), 1);
        assert!(
            calls[0]
                .last()
                .unwrap()
                .ends_with(",headRefOid,statusCheckRollup,reviewDecision")
        );

        rig.sweep().await;
        rig.sweep().await;
        assert_eq!(rig.sent().len(), 1);
    }

    #[tokio::test]
    async fn running_checks_wait() {
        let dir = tempfile::tempdir().unwrap();
        let rig = Rig::new(dir.path());
        rig.switch(true);
        rig.gh.answer(URL, view(&head('a'), running()));
        rig.sweep().await;
        assert!(rig.sent().is_empty());
        rig.gh.answer(URL, view(&head('a'), failing()));
        rig.sweep().await;
        assert_eq!(rig.sent().len(), 1);
    }

    #[tokio::test]
    async fn a_busy_session_or_queued_messages_hold_the_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut rig = Rig::new(dir.path());
        rig.switch(true);
        rig.gh.answer(URL, view(&head('a'), failing()));
        for status in [SessionStatus::Working, SessionStatus::AwaitingInput] {
            rig.live(status, None);
            rig.sweep().await;
            assert!(rig.sent().is_empty());
            assert_eq!(rig.status(), AutoFixStatus::Waiting);
        }
        rig.live(SessionStatus::Idle, None);
        *lock(&rig.requests.queued) = true;
        rig.sweep().await;
        assert!(rig.sent().is_empty());
        *lock(&rig.requests.queued) = false;
        // Idle now: asked without another read.
        let chats = rig.workspace.read_chats().unwrap();
        rig.auto_fix
            .review(&chats, &HashSet::from(["c"]), &rig.sessions);
        assert_eq!(rig.sent().len(), 1);
        assert_eq!(rig.gh.calls().len(), 3);
    }

    #[tokio::test]
    async fn a_push_that_still_fails_asks_again_until_three_tries() {
        let dir = tempfile::tempdir().unwrap();
        let mut rig = Rig::new(dir.path());
        rig.switch(true);
        for (n, c) in ['a', 'b', 'c'].into_iter().enumerate() {
            rig.gh.answer(URL, view(&head(c), failing()));
            rig.sweep().await;
            assert_eq!(rig.sent().len(), n + 1);
            assert!(rig.sent()[n].contains(&format!("Attempt {} of 3", n + 1)));
            rig.live(SessionStatus::Working, None);
            rig.sweep().await;
            rig.turn_ended(DoneStatus::Completed);
        }
        rig.gh.answer(URL, view(&head('d'), failing()));
        rig.sweep().await;
        assert_eq!(rig.sent().len(), 3);
        assert_eq!(
            rig.status(),
            AutoFixStatus::Paused(PauseReason::OutOfAttempts)
        );

        // Switching it off and on starts the count again.
        rig.switch(false);
        rig.switch(true);
        rig.sweep().await;
        assert_eq!(rig.sent().len(), 4);
        assert!(rig.sent()[3].contains("Attempt 1 of 3"));
    }

    #[tokio::test]
    async fn no_push_pauses_and_a_click_resumes() {
        let dir = tempfile::tempdir().unwrap();
        let mut rig = Rig::new(dir.path());
        rig.switch(true);
        rig.gh.answer(URL, view(&head('a'), failing()));
        rig.sweep().await;
        rig.turn_ended(DoneStatus::Completed);
        rig.sweep().await;
        assert_eq!(rig.status(), AutoFixStatus::Paused(PauseReason::NoPush));
        rig.sweep().await;
        assert_eq!(rig.sent().len(), 1);

        rig.switch(true);
        rig.sweep().await;
        assert_eq!(rig.sent().len(), 2);
    }

    #[tokio::test]
    async fn a_failed_fix_turn_pauses() {
        let dir = tempfile::tempdir().unwrap();
        let mut rig = Rig::new(dir.path());
        rig.switch(true);
        rig.gh.answer(URL, view(&head('a'), failing()));
        rig.sweep().await;
        rig.turn_ended(DoneStatus::Errored);
        rig.sweep().await;
        assert_eq!(rig.status(), AutoFixStatus::Paused(PauseReason::TurnFailed));
    }

    #[tokio::test]
    async fn a_send_that_fails_pauses() {
        let dir = tempfile::tempdir().unwrap();
        let rig = Rig::new(dir.path());
        rig.switch(true);
        *lock(&rig.requests.fail) = true;
        rig.gh.answer(URL, view(&head('a'), failing()));
        rig.sweep().await;
        assert_eq!(rig.status(), AutoFixStatus::Paused(PauseReason::SendFailed));
    }

    #[tokio::test]
    async fn green_checks_start_the_count_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut rig = Rig::new(dir.path());
        rig.switch(true);
        rig.gh.answer(URL, view(&head('a'), failing()));
        rig.sweep().await;
        rig.turn_ended(DoneStatus::Completed);
        rig.gh.answer(URL, view(&head('b'), passing()));
        rig.sweep().await;
        assert_eq!(rig.status(), AutoFixStatus::Watching);
        rig.gh.answer(URL, view(&head('c'), failing()));
        rig.sweep().await;
        assert!(rig.sent()[1].contains("Attempt 1 of 3"));
    }

    #[tokio::test]
    async fn merged_or_closed_stops_it() {
        let dir = tempfile::tempdir().unwrap();
        let rig = Rig::new(dir.path());
        rig.switch(true);
        for state in ["MERGED", "CLOSED"] {
            let mut closed = view(&head('a'), failing());
            closed["state"] = state.into();
            rig.gh.answer(URL, closed);
            rig.sweep().await;
        }
        assert!(rig.sent().is_empty());
    }

    #[tokio::test]
    async fn a_restart_keeps_the_progress_and_never_asks_twice() {
        let dir = tempfile::tempdir().unwrap();
        {
            let rig = Rig::new(dir.path());
            rig.switch(true);
            rig.gh.answer(URL, view(&head('a'), failing()));
            rig.sweep().await;
            assert_eq!(rig.sent().len(), 1);
            rig.workspace.flush();
        }
        // A new engine over the same store: the same failure asks nothing.
        let rig = Rig::over(workspace(dir.path()));
        rig.gh.answer(URL, view(&head('a'), failing()));
        rig.sweep().await;
        assert!(rig.sent().is_empty());
        assert_eq!(rig.status(), AutoFixStatus::Fixing { attempt: 1 });
    }

    #[tokio::test]
    async fn a_restart_mid_send_pauses() {
        let dir = tempfile::tempdir().unwrap();
        {
            let rig = Rig::new(dir.path());
            rig.switch(true);
            let generation = rig
                .workspace
                .sidebar_preferences_snapshot()
                .auto_fix_ci
                .links[0]
                .since_ms;
            let sending = halterio_proto::auto_fix_ci::AutoFixRun {
                generation,
                attempts: 1,
                asked_head: Some(head('a')),
                phase: AutoFixPhase::Sending {
                    head: head('a'),
                    at_ms: 1,
                },
            };
            rig.workspace
                .set_pull_request_auto_fix_run("c", URL, &sending)
                .unwrap();
            rig.workspace.flush();
        }
        let rig = Rig::over(workspace(dir.path()));
        rig.gh.answer(URL, view(&head('a'), failing()));
        rig.sweep().await;
        assert!(rig.sent().is_empty());
        assert_eq!(
            rig.status(),
            AutoFixStatus::Paused(PauseReason::SendUnknown)
        );
    }

    #[tokio::test]
    async fn the_switches_reach_the_preferences_through_mutate() {
        use halterio_rpc::{RpcService as _, methods};
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            Arc::new(crate::HarnessRegistry::new()),
            halterio_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        core.workspace
            .create_chat("c1", None, Some(&core.device_id), None, None)
            .unwrap();
        for op in [
            json!({"op": "setAutoFixCi", "on": true}),
            json!({"op": "setChatAutoFixCi", "chatId": "c1", "url": URL, "on": true}),
        ] {
            rpc.handle(methods::MUTATE, op).await.unwrap();
        }
        let preferences = core.workspace.sidebar_preferences_snapshot().auto_fix_ci;
        assert!(preferences.on && preferences.on_since_ms > 0);
        assert_eq!(preferences.links[0].on, Some(true));
        let refused = json!({"op": "setChatAutoFixCi", "chatId": "c1", "url": "nope", "on": true});
        assert!(rpc.handle(methods::MUTATE, refused).await.is_err());
        core.sessions.shutdown().await;
    }

    /// Trimmed from a real `gh pr view --json …,headRefOid,statusCheckRollup`
    /// (cli/cli#15052, 2026-11-14): nulls where a CheckRun has no context.
    #[tokio::test]
    async fn real_gh_output_reads_as_failed_with_the_failing_job() {
        let real = json!({
            "baseRefName": "trunk", "headRefName": "bagtoad/triage-ghmock-skill",
            "headRefOid": "f219d43648a38f528a207c6f707a678e986dc079",
            "headRepositoryOwner": {"id": "MDEyOk9yZ2FuaXphdGlvbjU5NzA0NzEx", "login": "cli"},
            "isCrossRepository": false, "number": 15052, "state": "OPEN",
            "title": "Make triage formatting checks nonblocking",
            "updatedAt": "2026-11-13T16:04:48Z", "url": "https://github.com/cli/cli/pull/15052",
            "statusCheckRollup": [
                {"__typename": "CheckRun", "name": "build (ubuntu-latest)", "context": null,
                 "status": "COMPLETED", "conclusion": "SUCCESS", "state": null,
                 "detailsUrl": "https://github.com/cli/cli/actions/runs/43458279745/job/131998131962",
                 "targetUrl": null, "workflowName": "Unit and Integration Tests"},
                {"__typename": "CheckRun", "name": "ready-for-review", "context": null,
                 "status": "COMPLETED", "conclusion": "SKIPPED", "state": null,
                 "detailsUrl": "https://github.com/cli/cli/actions/runs/43458281490/job/131998244699",
                 "targetUrl": null, "workflowName": "PR Triaging"},
                {"__typename": "CheckRun", "name": "integration-tests (macos-latest)",
                 "context": null, "status": "COMPLETED", "conclusion": "FAILURE", "state": null,
                 "detailsUrl": "https://github.com/cli/cli/actions/runs/43458279745/job/131998132505",
                 "targetUrl": null, "workflowName": "Unit and Integration Tests"},
            ],
        });
        let url = "https://github.com/cli/cli/pull/15052";
        let gh = ScriptedGh::default();
        gh.answer(url, real);
        let (summary, _, ci) = gh.cli().pull_request_ci(url).await.unwrap();
        assert_eq!(summary.head_ref, "bagtoad/triage-ghmock-skill");
        let ci = ci.unwrap();
        assert_eq!(ci.head, "f219d43648a38f528a207c6f707a678e986dc079");
        assert_eq!(Checks::of(&ci.checks), Checks::Failed);
        assert_eq!(
            failed_checks(&ci.checks),
            [FailedCheck {
                name: "integration-tests (macos-latest)".into(),
                link: "https://github.com/cli/cli/actions/runs/43458279745/job/131998132505".into(),
            }]
        );
    }

    #[test]
    fn a_view_without_a_usable_head_has_no_checks() {
        assert_eq!(
            PullRequestCi::from_view(&json!({"headRefOid": "nope"})),
            None
        );
        let ci = PullRequestCi::from_view(&json!({"headRefOid": head('A')})).unwrap();
        assert_eq!((ci.head, ci.checks), (head('a'), Vec::new()));
        assert!(ci.review_decision.is_empty());
        let reviewed = json!({"headRefOid": head('a'), "reviewDecision": "changes_requested"});
        assert_eq!(
            PullRequestCi::from_view(&reviewed).unwrap().review_decision,
            "CHANGES_REQUESTED"
        );
    }
}
