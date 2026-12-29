//! The Hive's pull request news (H4), driven through the real pull request
//! sweep with a scripted `gh`: what a bug is told, once, and what it isn't.

use super::*;
use crate::session_pull_requests::{SessionPullRequests, SweepMemory};
use crate::source_control::scripted::ScriptedGh;
use halterio_proto::session_pull_requests::PullRequestLinkSource;
use halterio_proto::{NativeTurnOutcome, SessionStatus};
use serde_json::json;
use tokio::sync::watch;

const URL: &str = "https://github.com/acme/app/pull/12";
const OTHER: &str = "https://github.com/acme/app/pull/40";

fn summary(url: &str, state: ChangeRequestState) -> halterio_proto::ChangeRequestSummary {
    halterio_proto::ChangeRequestSummary {
        provider: "github".into(),
        number: 12,
        title: "Fix the totals".into(),
        url: url.into(),
        state,
        base_ref: "main".into(),
        head_ref: "halterio/totals".into(),
    }
}

fn head(c: char) -> String {
    c.to_string().repeat(40)
}

/// `gh pr view` for `url`: its state, head, checks and review decision.
fn view(
    url: &str,
    state: &str,
    head: &str,
    checks: serde_json::Value,
    review: &str,
) -> serde_json::Value {
    let number: u64 = url.rsplit('/').next().unwrap().parse().unwrap();
    json!({
        "number": number, "title": "Fix the totals", "url": url, "state": state,
        "baseRefName": "main", "headRefName": "halterio/totals",
        "updatedAt": "2026-11-18T10:00:00Z", "isCrossRepository": false,
        "headRepositoryOwner": {"login": "acme"},
        "headRefOid": head, "statusCheckRollup": checks,
        "reviewDecision": if review.is_empty() { serde_json::Value::Null } else { json!(review) },
    })
}

fn running() -> serde_json::Value {
    json!([
        {"__typename": "CheckRun", "name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS",
         "detailsUrl": ""},
        {"__typename": "CheckRun", "name": "test", "status": "IN_PROGRESS", "conclusion": null,
         "detailsUrl": null},
    ])
}

fn failing() -> serde_json::Value {
    json!([
        {"__typename": "CheckRun", "name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS",
         "detailsUrl": ""},
        {"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "FAILURE",
         "detailsUrl": "https://github.com/acme/app/actions/runs/7/job/2"},
    ])
}

fn passing() -> serde_json::Value {
    json!([
        {"__typename": "CheckRun", "name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS",
         "detailsUrl": ""},
        {"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "SUCCESS",
         "detailsUrl": ""},
    ])
}

#[derive(Default)]
struct Mail {
    sent: Mutex<Vec<(String, String)>>,
    queued: Mutex<bool>,
    lead_drove: Mutex<bool>,
}

impl BugMail for Mail {
    fn queued(&self, _: &str) -> bool {
        *lock(&self.queued)
    }

    fn send(&self, chat: &Chat, text: &str) -> Result<(), String> {
        lock(&self.sent).push((chat.id.clone(), text.to_owned()));
        Ok(())
    }

    fn lead_drove(&self, _: &Chat) -> bool {
        *lock(&self.lead_drove)
    }
}

fn no_wait() -> Timing {
    Timing {
        debounce: Duration::ZERO,
        max_hold: Duration::ZERO,
        gap: Duration::ZERO,
    }
}

/// A bug `b` with a crew session `c` (its pull request [`URL`]), and a
/// session `x` that isn't its crew (its pull request [`OTHER`]), all on
/// device `d`.
struct Rig {
    dir: tempfile::TempDir,
    workspace: WorkspaceHost,
    gh: ScriptedGh,
    mail: Arc<Mail>,
    sessions: watch::Sender<Vec<Session>>,
    service: SessionPullRequests,
    hive: HiveWake,
    memory: SweepMemory,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let workspace = WorkspaceHost::open(
            Arc::new(halterio_sync::DocsStore::open(&dir.path().join("docs")).unwrap()),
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
            .create_chat("b", None, Some("d"), None, Some("/tmp".into()))
            .unwrap();
        workspace.rename_chat("b", "Checkout").unwrap();
        workspace
            .set_hive_bug("b", halterio_proto::hive::Species::Ant, &[], &[])
            .unwrap();
        workspace
            .create_chat_with_parent(
                "c",
                None,
                Some("d"),
                None,
                Some("/tmp".into()),
                Some("b".into()),
            )
            .unwrap();
        workspace.rename_chat("c", "Totals").unwrap();
        workspace
            .create_chat("x", None, Some("d"), None, Some("/tmp".into()))
            .unwrap();
        workspace
            .link_pull_request("c", URL, PullRequestLinkSource::Created)
            .unwrap();
        workspace
            .link_pull_request("x", OTHER, PullRequestLinkSource::Created)
            .unwrap();
        let mail = Arc::new(Mail::default());
        let (sessions, sessions_rx) = watch::channel(Vec::new());
        let gh = ScriptedGh::default();
        let hive = HiveWake::with_timing(workspace.clone(), mail.clone(), dir.path(), no_wait());
        let service = SessionPullRequests::unstarted(
            workspace.clone(),
            gh.cli(),
            sessions_rx,
            Some(hive.clone()),
        );
        Self {
            dir,
            workspace,
            gh,
            mail,
            sessions,
            service,
            hive,
            memory: SweepMemory::default(),
        }
    }

    /// What `gh` says about the crew's pull request from now on; the other
    /// session's fails the same way, to show it is never told.
    fn github(&self, state: &str, head: &str, checks: serde_json::Value, review: &str) {
        self.gh
            .answer(URL, view(URL, state, head, checks.clone(), review));
        self.gh
            .answer(OTHER, view(OTHER, state, head, checks, review));
    }

    /// One sweep that reads every pull request again. Returns what the bug
    /// was sent by it.
    async fn sweep(&mut self) -> Vec<String> {
        // The sweep reads the published chats, which follow a write a moment
        // later.
        let deadline = Instant::now() + Duration::from_secs(5);
        let current = || {
            let mut chats = self.workspace.read_chats().unwrap();
            chats.sort_by(|a, b| a.id.cmp(&b.id));
            let mut published = self.workspace.watch_chats().borrow().clone();
            published.sort_by(|a, b| a.id.cmp(&b.id));
            chats == published
        };
        while !current() {
            assert!(Instant::now() < deadline, "the chats weren't published");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let before = lock(&self.mail.sent).len();
        SessionPullRequests::forget_reads(&mut self.memory);
        self.service.sweep_once("d", &mut self.memory).await;
        lock(&self.mail.sent)[before..]
            .iter()
            .map(|(chat, text)| {
                assert_eq!(chat, "b", "only the bug is told");
                text.clone()
            })
            .collect()
    }

    fn live(&self, chat: &str, status: SessionStatus) {
        self.sessions.send_modify(|sessions| {
            sessions.retain(|session| session.chat_id != chat);
            sessions.push(Session {
                last_turn_outcome: None::<NativeTurnOutcome>,
                terminal_activity: None,
                last_completed_turn: None,
                chat_id: chat.into(),
                device_id: "d".into(),
                status,
                started_at: None,
                updated_at: Utc::now(),
                running_subagents: 0,
                open_dialogs: Vec::new(),
            });
        });
    }

    fn calls_with_checks(&self, url: &str) -> usize {
        self.gh
            .calls()
            .iter()
            .filter(|args| args.iter().any(|arg| arg == url))
            .filter(|args| args.iter().any(|arg| arg.contains("reviewDecision")))
            .count()
    }
}

#[tokio::test]
async fn a_bug_hears_each_change_of_its_crew_s_pull_request_once() {
    let mut rig = Rig::new();

    // First seen: taken as it is.
    rig.github("OPEN", &head('a'), running(), "");
    assert!(rig.sweep().await.is_empty());
    // The crew's read carries checks and review; the other session's doesn't.
    assert_eq!(rig.calls_with_checks(URL), 1);
    assert_eq!(rig.calls_with_checks(OTHER), 0);

    // Every check finished, one failed: one message, in a report's style.
    rig.github("OPEN", &head('a'), failing(), "");
    let sent = rig.sweep().await;
    assert_eq!(sent.len(), 1);
    let text = &sent[0];
    assert!(is_news(text), "{text}");
    assert!(
        text.contains("Crew session \"Totals\" (c), chat c, pull request #12 \"Fix the totals\""),
        "{text}"
    );
    assert!(text.contains(URL));
    assert!(text.contains(
        "Its checks finished on aaaaaaa and 1 failed: test (https://github.com/acme/app/actions/runs/7/job/2)."
    ), "{text}");
    assert!(!text.contains(OTHER), "not its crew");

    // Still failing on the same commit: told already.
    assert!(rig.sweep().await.is_empty());

    // A new push runs its checks (quiet), then they pass: news, once.
    rig.github("OPEN", &head('b'), running(), "");
    assert!(rig.sweep().await.is_empty());
    rig.github("OPEN", &head('b'), passing(), "");
    let sent = rig.sweep().await;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("- Its checks pass again."), "{}", sent[0]);
    assert!(rig.sweep().await.is_empty());

    // A review: changes asked for, then approved.
    rig.github("OPEN", &head('b'), passing(), "CHANGES_REQUESTED");
    let sent = rig.sweep().await;
    assert!(
        sent[0].contains("- A review asks for changes"),
        "{}",
        sent[0]
    );
    // Read with Halterio's tool: a held lead has no `gh` (review F2-2).
    assert!(sent[0].contains("`pull_request_comments`"), "{}", sent[0]);
    assert!(!sent[0].contains("gh pr"), "{}", sent[0]);
    rig.github("OPEN", &head('b'), passing(), "APPROVED");
    let sent = rig.sweep().await;
    assert!(sent[0].contains("- It was approved."), "{}", sent[0]);

    // Merged: told even though the merge settles the crew session.
    rig.github("MERGED", &head('b'), passing(), "APPROVED");
    let sent = rig.sweep().await;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("- It was merged."), "{}", sent[0]);
    assert!(rig.sweep().await.is_empty());
    assert_eq!(lock(&rig.mail.sent).len(), 5);
}

#[tokio::test]
async fn a_clean_pull_request_only_wakes_its_bug_for_the_review_and_the_merge() {
    let mut rig = Rig::new();
    rig.github("OPEN", &head('a'), running(), "");
    rig.sweep().await;
    rig.github("OPEN", &head('a'), passing(), "");
    assert!(
        rig.sweep().await.is_empty(),
        "passing without a failure isn't news"
    );
    rig.github("OPEN", &head('a'), passing(), "REVIEW_REQUIRED");
    assert!(rig.sweep().await.is_empty());
    rig.github("CLOSED", &head('a'), passing(), "");
    let sent = rig.sweep().await;
    assert!(
        sent[0].contains("- It was closed without merging."),
        "{}",
        sent[0]
    );
}

#[tokio::test]
async fn news_waits_while_the_bug_works_and_goes_out_as_one_message() {
    let mut rig = Rig::new();
    rig.github("OPEN", &head('a'), running(), "");
    rig.sweep().await;

    rig.live("b", SessionStatus::Working);
    rig.github("OPEN", &head('a'), failing(), "");
    assert!(rig.sweep().await.is_empty(), "never into a running turn");
    rig.github("OPEN", &head('a'), failing(), "CHANGES_REQUESTED");
    assert!(rig.sweep().await.is_empty());

    rig.live("b", SessionStatus::Idle);
    *lock(&rig.mail.queued) = true;
    assert!(
        rig.sweep().await.is_empty(),
        "nor ahead of a queued message"
    );
    *lock(&rig.mail.queued) = false;
    let sent = rig.sweep().await;
    assert_eq!(sent.len(), 1, "one message for both");
    assert!(sent[0].contains("- A review asks for changes"));
    assert!(sent[0].contains("- Its checks finished on aaaaaaa and 1 failed"));
}

/// H11: a paused bug's news is held for its resume, even while it runs a
/// turn the person started, and held once.
#[tokio::test]
async fn a_paused_bug_s_news_is_held_once_and_not_sent() {
    let mut rig = Rig::new();
    rig.workspace.set_hive_paused("b", true).unwrap();
    rig.github("OPEN", &head('a'), running(), "");
    rig.sweep().await;
    let held = crate::hive_pause::HeldStore::at(rig.dir.path());
    let told_before = std::fs::read(rig.dir.path().join(STORE_FILE)).unwrap();

    rig.live("b", SessionStatus::Working);
    rig.github("OPEN", &head('a'), failing(), "");
    assert!(rig.sweep().await.is_empty(), "nothing is sent");
    assert_eq!(held.count("b"), 1);
    assert!(rig.sweep().await.is_empty());
    assert_eq!(held.count("b"), 1, "the bug counts as told");

    // The engine stopped after holding it but before saving that the bug
    // was told (so the held store still knew the news by its key), and the
    // person resumed the bug meanwhile: the news found again goes with the
    // resume message, not on its own as well.
    std::fs::write(rig.dir.path().join(STORE_FILE), &told_before).unwrap();
    let stored: Stored = serde_json::from_slice(&told_before).unwrap();
    held.remember("b", held_key(URL, stored.told.get(&key("b", URL))));
    rig.workspace.set_hive_paused("b", false).unwrap();
    rig.live("b", SessionStatus::Idle);
    let hive = HiveWake::with_timing(
        rig.workspace.clone(),
        rig.mail.clone(),
        rig.dir.path(),
        no_wait(),
    );
    rig.service = SessionPullRequests::unstarted(
        rig.workspace.clone(),
        rig.gh.cli(),
        rig.sessions.subscribe(),
        Some(hive.clone()),
    );
    rig.hive = hive;
    rig.memory = SweepMemory::default();
    assert!(rig.sweep().await.is_empty(), "held, so not sent again");
    assert_eq!(held.count("b"), 1, "nor held twice");
    assert!(rig.sweep().await.is_empty());

    // Something new after the resume goes as usual.
    rig.github("OPEN", &head('a'), failing(), "APPROVED");
    let sent = rig.sweep().await;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("- It was approved.") && !sent[0].contains("failed"));
}

/// H11 review: what a pull request's news is held by is let go once the
/// bug counts as told, so news later found under the same told state (a
/// failure, a pass, a failure again) still reaches the bug.
#[tokio::test]
async fn news_after_a_resume_is_told_even_when_the_pull_request_comes_back_to_where_it_was() {
    let mut rig = Rig::new();
    rig.workspace.set_hive_paused("b", true).unwrap();
    rig.github("OPEN", &head('a'), passing(), "");
    rig.sweep().await;
    let held = crate::hive_pause::HeldStore::at(rig.dir.path());
    let stored: Stored =
        serde_json::from_slice(&std::fs::read(rig.dir.path().join(STORE_FILE)).unwrap()).unwrap();
    let held_by = held_key(URL, stored.told.get(&key("b", URL)));

    rig.github("OPEN", &head('a'), failing(), "");
    assert!(rig.sweep().await.is_empty(), "held while paused");
    assert_eq!(held.count("b"), 1);
    assert!(!held.taken("b", &held_by), "saved as told, so its key is let go");

    rig.workspace.set_hive_paused("b", false).unwrap();
    rig.github("OPEN", &head('a'), passing(), "");
    let sent = rig.sweep().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("- Its checks pass again."));

    // Told is now as it was before the held failure: a new failure is news.
    rig.github("OPEN", &head('a'), failing(), "");
    let sent = rig.sweep().await;
    assert_eq!(sent.len(), 1, "the new failure is told: {sent:?}");
    assert!(sent[0].contains("failed"));
}

#[tokio::test]
async fn what_the_crew_session_will_report_itself_isn_t_told() {
    let mut rig = Rig::new();
    rig.github("OPEN", &head('a'), running(), "");
    rig.sweep().await;

    // The crew session works on a turn its lead gave it: its checks and its
    // merge are in the report it sends when the turn ends.
    rig.live("c", SessionStatus::Working);
    *lock(&rig.mail.lead_drove) = true;
    rig.github("OPEN", &head('a'), failing(), "");
    assert!(rig.sweep().await.is_empty());
    rig.github("MERGED", &head('a'), failing(), "APPROVED");
    let sent = rig.sweep().await;
    assert_eq!(sent.len(), 1, "a review is told anyway");
    assert!(sent[0].contains("- It was approved."));
    assert!(
        !sent[0].contains("merged") && !sent[0].contains("failed"),
        "{}",
        sent[0]
    );

    // Its turn ends: nothing of that is told afterwards.
    rig.live("c", SessionStatus::Idle);
    assert!(rig.sweep().await.is_empty());
}

#[tokio::test]
async fn a_person_working_in_the_crew_session_doesn_t_hide_the_news() {
    let mut rig = Rig::new();
    rig.github("OPEN", &head('a'), running(), "");
    rig.sweep().await;
    // The person typed into it: its turn isn't reported to the lead.
    rig.live("c", SessionStatus::Working);
    *lock(&rig.mail.lead_drove) = false;
    rig.github("OPEN", &head('a'), failing(), "");
    assert_eq!(rig.sweep().await.len(), 1);
}

#[tokio::test]
async fn a_failure_the_crew_session_is_asked_to_fix_isn_t_told() {
    let mut rig = Rig::new();
    rig.workspace
        .set_pull_request_auto_fix("c", URL, true)
        .unwrap();
    rig.github("OPEN", &head('a'), running(), "");
    rig.sweep().await;
    rig.github("OPEN", &head('a'), failing(), "");
    assert!(rig.sweep().await.is_empty());
    // Fixed: no "pass again" for a failure nobody was told.
    rig.github("OPEN", &head('b'), passing(), "");
    assert!(rig.sweep().await.is_empty());
}

#[tokio::test]
async fn news_is_told_once_across_a_restart_and_a_merge_while_down_is_not_lost() {
    let mut rig = Rig::new();
    rig.github("OPEN", &head('a'), running(), "");
    rig.sweep().await;
    rig.github("OPEN", &head('a'), failing(), "");
    assert_eq!(rig.sweep().await.len(), 1);

    // The engine restarts: a new watcher over the same store.
    let restart = |rig: &mut Rig| {
        let hive = HiveWake::with_timing(
            rig.workspace.clone(),
            rig.mail.clone(),
            rig.dir.path(),
            no_wait(),
        );
        rig.service = SessionPullRequests::unstarted(
            rig.workspace.clone(),
            rig.gh.cli(),
            rig.sessions.subscribe(),
            Some(hive.clone()),
        );
        rig.hive = hive;
        rig.memory = SweepMemory::default();
    };
    restart(&mut rig);
    assert!(
        rig.sweep().await.is_empty(),
        "the failure was told before the restart"
    );

    // Merged while the engine was down; it learns from the synced link.
    rig.workspace
        .set_pull_request_summary("c", URL, &summary(URL, ChangeRequestState::Merged))
        .unwrap();
    restart(&mut rig);
    let preferences = rig.workspace.sidebar_preferences_snapshot();
    let chats = rig.workspace.read_chats().unwrap();
    let hosted: HashSet<&str> = chats
        .iter()
        .filter(|c| !c.archived)
        .map(|c| c.id.as_str())
        .collect();
    assert!(
        preferences
            .pull_requests
            .iter()
            .any(|link| link.is_merged())
    );
    rig.hive.review(&chats, &hosted, &[], Instant::now());
    let sent = lock(&rig.mail.sent).clone();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].1.contains("- It was merged."));
}

#[tokio::test]
async fn a_bug_out_of_the_hive_settled_or_quiet_hears_nothing() {
    for how in ["out", "settled", "quiet", "deleted"] {
        let mut rig = Rig::new();
        rig.github("OPEN", &head('a'), running(), "");
        rig.sweep().await;
        match how {
            "out" => rig.workspace.remove_hive_bug("b").unwrap(),
            "settled" => {
                rig.workspace.set_chat_archived("b", true).unwrap();
            }
            "quiet" => rig
                .workspace
                .set_hive_pull_request_news("b", false)
                .unwrap(),
            _ => {
                rig.workspace.delete_chat("b").unwrap();
            }
        }
        rig.github("OPEN", &head('a'), failing(), "CHANGES_REQUESTED");
        assert!(rig.sweep().await.is_empty(), "{how}");
        assert_eq!(
            rig.calls_with_checks(URL),
            1,
            "{how}: no checks read for it"
        );

        // Back, with pull request news on: what happened meanwhile is old.
        if how == "quiet" {
            rig.workspace.set_hive_pull_request_news("b", true).unwrap();
            assert!(rig.sweep().await.is_empty(), "{how}: taken as it is");
            rig.github("MERGED", &head('a'), failing(), "CHANGES_REQUESTED");
            assert_eq!(rig.sweep().await.len(), 1, "{how}: then news again");
        }
    }
}

#[tokio::test]
async fn a_crew_session_on_another_computer_tells_its_merge() {
    let mut rig = Rig::new();
    rig.workspace
        .create_chat_with_parent(
            "far",
            None,
            Some("e"),
            None,
            Some("/tmp".into()),
            Some("b".into()),
        )
        .unwrap();
    let far = "https://github.com/acme/app/pull/77";
    rig.workspace
        .link_pull_request("far", far, PullRequestLinkSource::Created)
        .unwrap();
    let summary = |state| {
        let mut summary = summary(far, state);
        summary.number = 77;
        summary
    };
    // That computer's sweep reads it and saves the state in the synced link.
    rig.workspace
        .set_pull_request_summary("far", far, &summary(ChangeRequestState::Open))
        .unwrap();
    rig.github("OPEN", &head('a'), running(), "");
    assert!(rig.sweep().await.is_empty());
    assert!(
        rig.gh
            .calls()
            .iter()
            .all(|args| !args.iter().any(|arg| arg == far)),
        "not read here"
    );
    rig.workspace
        .set_pull_request_summary("far", far, &summary(ChangeRequestState::Merged))
        .unwrap();
    let sent = rig.sweep().await;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("pull request #77"), "{}", sent[0]);
    assert!(sent[0].contains("- It was merged."));
}

#[tokio::test]
async fn news_is_debounced_and_spaced_out() {
    let rig = Rig::new();
    let timing = Timing::default();
    let hive = HiveWake::with_timing(
        rig.workspace.clone(),
        rig.mail.clone(),
        &rig.dir.path().join("spaced"),
        timing,
    );
    let ci = |checks: serde_json::Value, review: &str| {
        PullRequestCi::from_view(&json!({
            "headRefOid": head('a'), "statusCheckRollup": checks, "reviewDecision": review,
        }))
        .unwrap()
    };
    rig.workspace
        .set_pull_request_summary("c", URL, &summary(URL, ChangeRequestState::Open))
        .unwrap();
    let chats = rig.workspace.read_chats().unwrap();
    let hosted: HashSet<&str> = chats.iter().map(|c| c.id.as_str()).collect();
    let start = Instant::now();
    let review = |at: Duration| {
        hive.review(&chats, &hosted, &[], start + at);
        lock(&rig.mail.sent).len()
    };
    hive.note_read(URL, &ci(running(), ""));
    assert_eq!(review(Duration::ZERO), 0);
    hive.note_read(URL, &ci(failing(), ""));
    assert_eq!(review(Duration::from_secs(1)), 0);
    // Changed again before the debounce ran out: it starts over.
    hive.note_read(URL, &ci(failing(), "CHANGES_REQUESTED"));
    assert_eq!(review(Duration::from_secs(60)), 0);
    assert_eq!(
        review(Duration::from_secs(60) + timing.debounce - Duration::from_secs(1)),
        0
    );
    assert_eq!(review(Duration::from_secs(60) + timing.debounce), 1);
    let sent_at = Duration::from_secs(60) + timing.debounce;
    // Within the gap, the next news waits, settled or not.
    hive.note_read(URL, &ci(failing(), "APPROVED"));
    let next = sent_at + Duration::from_secs(1);
    assert_eq!(review(next), 1);
    assert_eq!(review(next + timing.debounce), 1);
    assert_eq!(review(sent_at + timing.gap), 2);
    assert_eq!(review(sent_at + timing.gap * 3), 2, "once");
}

#[test]
fn what_counts_as_news() {
    let now = |state, checks, review, head: &str| Now {
        state,
        head: head.into(),
        checks,
        failed: Vec::new(),
        review,
    };
    let open = |checks, review| now(PrState::Open, checks, review, "a");
    let base = open(CheckState::Running, Review::None).told();
    assert!(news(&base, &open(CheckState::Running, Review::None)).is_empty());
    assert!(news(&base, &open(CheckState::Passed, Review::None)).is_empty());
    assert!(news(&base, &open(CheckState::None, Review::None)).is_empty());
    let failed = news(&base, &open(CheckState::Failed, Review::None));
    assert!(matches!(failed[..], [News::ChecksFailed { .. }]));

    // Told: the same commit failing again is old; another commit's isn't.
    let mut told = base.clone();
    settle(
        &mut told,
        &open(CheckState::Failed, Review::None),
        &failed,
        true,
    );
    assert!(told.failing);
    assert!(news(&told, &open(CheckState::Failed, Review::None)).is_empty());
    assert_eq!(
        news(
            &told,
            &now(PrState::Open, CheckState::Failed, Review::None, "b")
        )
        .len(),
        1
    );
    assert_eq!(
        news(&told, &open(CheckState::Passed, Review::None)),
        [News::ChecksPass]
    );

    // Merged with failing checks: only the merge.
    assert_eq!(
        news(
            &told,
            &now(PrState::Merged, CheckState::Failed, Review::None, "b")
        ),
        [News::Merged]
    );
    // Told merged: nothing after it.
    let mut merged = told.clone();
    merged.state = PrState::Merged;
    assert!(
        news(
            &merged,
            &now(PrState::Merged, CheckState::Passed, Review::Approved, "c")
        )
        .is_empty()
    );

    // A review taken back isn't news; the next decision is.
    let mut approved = base.clone();
    approved.review = Review::Approved;
    let dismissed = open(CheckState::Running, Review::None);
    assert!(news(&approved, &dismissed).is_empty());
    settle(&mut approved, &dismissed, &[], false);
    assert_eq!(
        news(&approved, &open(CheckState::Running, Review::Approved)),
        [News::Approved]
    );
}

/// H13: news about the pull request of a crew session one of the bug's
/// other conversations started goes to that conversation, batched apart
/// from the bug's own; while the bug is paused it is held for the bug.
#[tokio::test]
async fn a_conversation_s_crew_news_goes_to_the_conversation() {
    let mut rig = Rig::new();
    rig.workspace
        .create_chat("t", None, Some("d"), None, Some("/tmp".into()))
        .unwrap();
    rig.workspace.rename_chat("t", "Morning check").unwrap();
    rig.workspace.set_hive_thread("t", "b").unwrap();
    rig.workspace
        .create_chat_with_parent("c2", None, Some("d"), None, Some("/tmp".into()), Some("t".into()))
        .unwrap();
    rig.workspace.rename_chat("c2", "Release notes").unwrap();
    rig.workspace.unlink_pull_request("x", OTHER).unwrap();
    rig.workspace
        .link_pull_request("c2", OTHER, PullRequestLinkSource::Created)
        .unwrap();
    // Like `Rig::sweep`, but says who was told.
    async fn sweep(rig: &mut Rig) -> Vec<(String, String)> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut chats = rig.workspace.read_chats().unwrap();
            chats.sort_by(|a, b| a.id.cmp(&b.id));
            let mut published = rig.workspace.watch_chats().borrow().clone();
            published.sort_by(|a, b| a.id.cmp(&b.id));
            if chats == published {
                break;
            }
            assert!(Instant::now() < deadline, "the chats weren't published");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let before = lock(&rig.mail.sent).len();
        SessionPullRequests::forget_reads(&mut rig.memory);
        rig.service.sweep_once("d", &mut rig.memory).await;
        let mut sent = lock(&rig.mail.sent)[before..].to_vec();
        sent.sort();
        sent
    }

    rig.github("OPEN", &head('a'), running(), "");
    assert!(sweep(&mut rig).await.is_empty());
    rig.github("OPEN", &head('a'), failing(), "");
    let sent = sweep(&mut rig).await;
    assert_eq!(sent.len(), 2, "{sent:#?}");
    assert_eq!(sent[0].0, "b");
    assert!(sent[0].1.contains("\"Totals\"") && !sent[0].1.contains("Release notes"));
    assert_eq!(sent[1].0, "t", "the conversation that started it");
    assert!(sent[1].1.contains("Crew session \"Release notes\" (c2)"), "{}", sent[1].1);

    // Paused: both wait for the bug's one resume message.
    rig.workspace.set_hive_paused("b", true).unwrap();
    rig.github("OPEN", &head('a'), failing(), "APPROVED");
    assert!(sweep(&mut rig).await.is_empty());
    let held = crate::hive_pause::HeldStore::at(rig.dir.path());
    assert_eq!(held.count("b"), 2);
    assert_eq!(held.count("t"), 0);
}

/// H13 × H4: a deleted bug's conversation is a plain session again, so its
/// crew's pull request news starts no turn in it.
#[tokio::test]
async fn a_deleted_bug_s_conversation_hears_no_news() {
    let mut rig = Rig::new();
    rig.workspace
        .create_chat("t", None, Some("d"), None, Some("/tmp".into()))
        .unwrap();
    rig.workspace.rename_chat("t", "Morning check").unwrap();
    rig.workspace.set_hive_thread("t", "b").unwrap();
    rig.workspace
        .create_chat_with_parent("c2", None, Some("d"), None, Some("/tmp".into()), Some("t".into()))
        .unwrap();
    rig.workspace.unlink_pull_request("x", OTHER).unwrap();
    rig.workspace
        .link_pull_request("c2", OTHER, PullRequestLinkSource::Created)
        .unwrap();
    rig.workspace.delete_chat("b").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    for checks in [running(), failing()] {
        rig.github("OPEN", &head('a'), checks, "");
        loop {
            let mut chats = rig.workspace.read_chats().unwrap();
            chats.sort_by(|a, b| a.id.cmp(&b.id));
            let mut published = rig.workspace.watch_chats().borrow().clone();
            published.sort_by(|a, b| a.id.cmp(&b.id));
            if chats == published {
                break;
            }
            assert!(Instant::now() < deadline, "the chats weren't published");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        SessionPullRequests::forget_reads(&mut rig.memory);
        rig.service.sweep_once("d", &mut rig.memory).await;
    }
    let sent = lock(&rig.mail.sent).clone();
    assert!(sent.is_empty(), "{sent:#?}");
}
