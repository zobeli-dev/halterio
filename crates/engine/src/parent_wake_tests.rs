use super::*;

const DEVICE: &str = "dev-local";

fn chat(id: &str, parent: Option<&str>, created_at: DateTime<Utc>) -> Chat {
    serde_json::from_value(serde_json::json!({
        "id": id, "deviceId": DEVICE, "title": id, "archived": false,
        "parentChatId": parent, "createdAt": created_at,
    }))
    .unwrap()
}

fn key(turn: &str) -> String {
    completion_key(finished_at(turn).timestamp_millis())
}

/// A distinct finish time per turn label.
fn finished_at(turn: &str) -> DateTime<Utc> {
    let hash = turn.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    DateTime::from_timestamp_millis(1_700_000_000_000 + (hash % 1_000_000_000) as i64).unwrap()
}

/// `turn` is the latest completed turn; the engine stamps its outcome. This
/// leaves `lastCompletedTurn` empty, as a turn closed after parking does.
fn session(chat_id: &str, status: halterio_proto::SessionStatus, turn: Option<&str>) -> Session {
    Session {
        chat_id: chat_id.into(),
        device_id: DEVICE.into(),
        status,
        started_at: None,
        updated_at: Utc::now(),
        last_completed_turn: None,
        last_turn_outcome: turn.map(|turn| halterio_proto::NativeTurnOutcome {
            status: halterio_proto::DoneStatus::Completed,
            finished_at: finished_at(turn),
            limit: None,
            retry: None,
        }),
        terminal_activity: None,
        running_subagents: 0,
        open_dialogs: Vec::new(),
    }
}

use halterio_proto::SessionStatus::{AwaitingInput, Errored, Idle, Working};

struct Rig {
    tracker: Tracker,
    chats: Vec<Chat>,
    at: Instant,
    started: DateTime<Utc>,
}

impl Rig {
    /// A parent with two children, all created after the engine started.
    fn new() -> Self {
        let started = Utc::now() - chrono::Duration::minutes(1);
        let later = started + chrono::Duration::seconds(1);
        Self {
            tracker: Tracker::new(Stored::default(), started),
            chats: vec![
                chat("parent", None, later),
                chat("kid-a", Some("parent"), later),
                chat("kid-b", Some("parent"), later),
            ],
            at: Instant::now(),
            started,
        }
    }

    fn observe(&mut self, sessions: &[Session]) {
        self.observe_driven(sessions, true);
    }

    fn observe_driven(&mut self, sessions: &[Session], driven: bool) {
        let drove = move |c: &Chat| driven.then(|| c.parent_chat_id.clone()).flatten();
        self.tracker
            .observe(sessions, &self.chats, DEVICE, Utc::now(), self.at, &drove);
    }

    fn later(&mut self, by: Duration) {
        self.at += by;
    }

    /// The reports due now, as `(parent, [(child, kind)])`.
    fn due(&mut self, parent: ParentState) -> Vec<(String, Vec<(String, ReportKind)>)> {
        self.tracker
            .due(self.at, true, &|_| parent)
            .0
            .into_iter()
            .map(|(id, reports, held)| {
                assert_eq!(
                    held,
                    parent == ParentState::Paused,
                    "held only for a paused bug"
                );
                (id, reports.into_iter().map(|r| (r.child, r.kind)).collect())
            })
            .collect()
    }
}

#[test]
fn a_finished_turn_waits_for_the_parent_and_goes_out_once() {
    let mut rig = Rig::new();
    rig.observe(&[session("kid-a", Working, None)]);
    rig.observe(&[session("kid-a", Idle, Some("t1"))]);
    // Too soon to send: another child may finish in a moment.
    assert_eq!(rig.due(ParentState::Idle), []);
    rig.later(COALESCE);
    // A parent mid-turn hears about it only after its turn.
    assert_eq!(rig.due(ParentState::Busy), []);
    assert_eq!(
        rig.due(ParentState::Idle),
        [(
            "parent".to_owned(),
            vec![("kid-a".to_owned(), ReportKind::Finished)]
        )]
    );
    assert_eq!(rig.tracker.stored.handled["kid-a"], key("t1"));
    // The same turn, seen again (a heartbeat, a restart's first look), is old news.
    rig.observe(&[session("kid-a", Idle, Some("t1"))]);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle), []);
}

/// H13: a turn another lead of the child's bug started is reported to that
/// lead, the one that asked; the child's parent hears nothing of it.
#[test]
fn a_turn_another_lead_drove_is_reported_to_that_lead() {
    let mut rig = Rig::new();
    let drove = |c: &Chat| (c.id == "kid-a").then(|| "other-lead".to_owned());
    for sessions in [
        [
            session("kid-a", Working, None),
            session("kid-b", Working, None),
        ],
        [
            session("kid-a", Idle, Some("t1")),
            session("kid-b", Idle, Some("b1")),
        ],
    ] {
        rig.tracker
            .observe(&sessions, &rig.chats, DEVICE, Utc::now(), rig.at, &drove);
    }
    rig.later(COALESCE);
    assert_eq!(
        rig.due(ParentState::Idle),
        [(
            "other-lead".to_owned(),
            vec![("kid-a".to_owned(), ReportKind::Finished)]
        )]
    );
    // Nobody drove kid-b's turn: let go, as before.
    assert_eq!(rig.tracker.stored.handled["kid-b"], key("b1"));
}

#[test]
fn children_that_finish_together_report_in_one_message() {
    let mut rig = Rig::new();
    rig.observe(&[
        session("kid-a", Idle, Some("a1")),
        session("kid-b", Working, None),
    ]);
    rig.later(Duration::from_millis(1500));
    rig.observe(&[
        session("kid-a", Idle, Some("a1")),
        session("kid-b", Idle, Some("b1")),
    ]);
    rig.later(Duration::from_millis(1500));
    // kid-b's report restarted the wait.
    assert_eq!(rig.due(ParentState::Idle), []);
    rig.later(COALESCE);
    let due = rig.due(ParentState::Idle);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].1.len(), 2, "{due:?}");
}

#[test]
fn a_turn_the_person_typed_is_not_reported() {
    let mut rig = Rig::new();
    rig.observe_driven(&[session("kid-a", Idle, Some("t1"))], false);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle), []);
    // Let go for good, so it isn't asked about again.
    assert_eq!(rig.tracker.stored.handled["kid-a"], key("t1"));
    rig.observe(&[session("kid-a", Idle, Some("t1"))]);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle), []);
}

#[test]
fn a_wait_that_returned_the_result_cancels_its_report() {
    let mut rig = Rig::new();
    rig.observe(&[session("kid-a", Idle, Some("t1"))]);
    assert!(rig.tracker.seen("kid-a", Some(key("t1"))));
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle), []);
    // A seen that arrives first stops the report from being queued at all.
    rig.tracker.seen("kid-b", Some(key("b1")));
    rig.observe(&[session("kid-b", Idle, Some("b1"))]);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle), []);
}

#[test]
fn a_rejected_first_run_reports_once_unless_a_wait_saw_it() {
    let mut rig = Rig::new();
    let start = |child: &str, command: &str| RejectedStart {
        child: child.into(),
        parent: "parent".into(),
        key: rejected_key(command),
        reason: "invalid reference: no-such-ref".into(),
    };
    rig.tracker
        .observe_rejected(vec![start("kid-a", "c1"), start("kid-b", "c2")], rig.at);
    // The parent's wait returned kid-b's rejection.
    rig.tracker.seen("kid-b", Some(rejected_key("c2")));
    rig.later(COALESCE);
    assert_eq!(
        rig.due(ParentState::Idle),
        [(
            "parent".to_owned(),
            vec![("kid-a".to_owned(), ReportKind::Failed)]
        )]
    );
    // Seen every tick until a session row shows up: old news.
    rig.tracker
        .observe_rejected(vec![start("kid-a", "c1"), start("kid-b", "c2")], rig.at);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle), []);
    // A retry the host rejects too is news again.
    rig.tracker
        .observe_rejected(vec![start("kid-a", "c3")], rig.at);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle).len(), 1);
    let block = rejected_block(
        "0123456789abcdef",
        Some("Bad"),
        "invalid reference: no-such-ref",
    );
    assert!(
        block.starts_with(
            "Side chat \"Bad\" (01234567), chat 0123456789abcdef, never started: its device rejected"
        ),
        "{block}"
    );
    assert!(
        block.contains("Reason: invalid reference: no-such-ref"),
        "{block}"
    );
}

#[test]
fn questions_and_failures_report_once_per_change() {
    let mut rig = Rig::new();
    rig.observe(&[
        session("kid-a", Working, None),
        session("kid-b", Working, None),
    ]);
    rig.observe(&[
        session("kid-a", AwaitingInput, None),
        session("kid-b", Errored, None),
    ]);
    rig.observe(&[
        session("kid-a", AwaitingInput, None),
        session("kid-b", Errored, None),
    ]);
    rig.later(COALESCE);
    let mut kinds: Vec<_> = rig.due(ParentState::Idle).remove(0).1;
    kinds.sort_by_key(|(child, _)| child.clone());
    assert_eq!(
        kinds,
        [
            ("kid-a".to_owned(), ReportKind::NeedsInput),
            ("kid-b".to_owned(), ReportKind::Failed)
        ]
    );
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle), []);
}

#[test]
fn an_upgrade_does_not_report_old_turns_but_a_restart_catches_up() {
    // Children from before the engine started, never reported: seeded.
    let mut rig = Rig::new();
    let before = rig.started - chrono::Duration::hours(1);
    rig.chats = vec![
        chat("parent", None, before),
        chat("kid-a", Some("parent"), before),
        chat("kid-b", Some("parent"), before),
    ];
    rig.observe(&[session("kid-a", Idle, Some("old"))]);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle), []);
    assert_eq!(rig.tracker.stored.handled["kid-a"], key("old"));

    // After a restart, a turn that finished while the engine was down is
    // reported: the stored turn says it's new.
    let stored = rig.tracker.stored.clone();
    rig.tracker = Tracker::new(stored, Utc::now());
    rig.observe(&[session("kid-a", Idle, Some("new"))]);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle).len(), 1);
}

#[test]
fn reports_are_dropped_for_a_gone_parent_or_with_the_setting_off() {
    let mut rig = Rig::new();
    rig.observe(&[session("kid-a", Idle, Some("t1"))]);
    assert_eq!(rig.due(ParentState::Gone), []);
    assert!(rig.tracker.pending.is_empty());
    assert_eq!(rig.tracker.stored.handled["kid-a"], key("t1"));

    rig.observe(&[session("kid-a", Idle, Some("t2"))]);
    rig.later(COALESCE);
    let (deliveries, _) = rig.tracker.due(rig.at, false, &|_| ParentState::Idle);
    assert!(deliveries.is_empty());
    assert!(rig.tracker.pending.is_empty());
}

#[test]
fn an_opted_out_or_archived_child_never_reports() {
    let mut rig = Rig::new();
    rig.tracker.set_report("kid-a", false);
    rig.chats[2].archived = true;
    rig.observe(&[
        session("kid-a", Idle, Some("a1")),
        session("kid-b", Errored, Some("b1")),
    ]);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle), []);
    rig.tracker.set_report("kid-a", true);
    rig.observe(&[session("kid-a", Idle, Some("a2"))]);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle).len(), 1);
}

#[test]
fn a_parent_on_another_device_is_its_own_engines_job() {
    let mut rig = Rig::new();
    rig.chats[0].device_id = "dev-other".into();
    rig.observe(&[session("kid-a", Idle, Some("t1"))]);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle), []);
    assert!(rig.tracker.stored.handled.is_empty());
}

#[test]
fn a_runaway_loop_is_held_back() {
    let mut rig = Rig::new();
    for n in 0..RATE_MAX + 3 {
        rig.observe(&[session("kid-a", Idle, Some(&format!("t{n}")))]);
        rig.later(COALESCE);
        let due = rig.due(ParentState::Idle);
        assert_eq!(due.len(), usize::from(n < RATE_MAX), "report {n}");
    }
    // The window moves on.
    rig.later(RATE_WINDOW);
    rig.observe(&[session("kid-a", Idle, Some("fresh"))]);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle).len(), 1);
}

/// H22: past the limit a report is let go, and an answer waits: its asker
/// ended its turn to hear it.
#[test]
fn past_the_limit_an_answer_waits_and_isnt_lost() {
    let mut rig = Rig::new();
    for n in 0..RATE_MAX {
        rig.observe(&[session("kid-a", Idle, Some(&format!("t{n}")))]);
        rig.later(COALESCE);
        assert_eq!(rig.due(ParentState::Idle).len(), 1, "report {n}");
    }
    let ask = Ask {
        id: "q1".into(),
        asker: "parent".into(),
        asker_bug: "parent".into(),
        bug: "api".into(),
        text: "?".into(),
        at: Utc::now(),
        sent_at: None,
        before: None,
        turns: Vec::new(),
    };
    rig.tracker.stored.asks.push(ask.clone());
    rig.tracker
        .observe_answers(vec![(ask, AskEnd::Answered("Yes.".into()))], rig.at);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle), []);
    assert_eq!(rig.tracker.stored.asks.len(), 1, "a restart would still have it");
    rig.later(RATE_WINDOW);
    assert_eq!(
        rig.due(ParentState::Idle),
        [("parent".to_owned(), vec![("api".to_owned(), ReportKind::Finished)])]
    );
    assert!(rig.tracker.stored.asks.is_empty());
}

/// H11: a paused bug's reports are handed over to be held even while it
/// runs a turn the person started, after the same coalescing, and holding
/// them wakes nobody, so the runaway limit doesn't count them.
#[test]
fn a_paused_bug_s_reports_are_held_whatever_it_does_and_never_rate_limited() {
    let mut rig = Rig::new();
    rig.observe(&[session("kid-a", Idle, Some("t1"))]);
    assert_eq!(rig.due(ParentState::Paused), [], "coalescing first");
    rig.later(COALESCE);
    assert_eq!(
        rig.due(ParentState::Paused),
        [(
            "parent".to_string(),
            vec![("kid-a".to_string(), ReportKind::Finished)]
        )]
    );
    assert_eq!(rig.due(ParentState::Paused), [], "once");
    for n in 0..RATE_MAX + 1 {
        rig.observe(&[session("kid-a", Idle, Some(&format!("u{n}")))]);
        rig.later(COALESCE);
        assert_eq!(rig.due(ParentState::Paused).len(), 1, "report {n}");
    }
    // A paused bug is paused whatever its session does; archived, gone.
    let paused: HashSet<String> = ["parent".to_string()].into();
    let working = [session("parent", Working, None)];
    let now = Utc::now();
    let parent = Some(&rig.chats[0]);
    assert_eq!(
        parent_state(parent, working.first(), now, &paused),
        ParentState::Paused
    );
    assert_eq!(
        parent_state(parent, working.first(), now, &HashSet::new()),
        ParentState::Busy
    );
    let mut archived = rig.chats.clone();
    archived[0].archived = true;
    assert_eq!(
        parent_state(archived.first(), working.first(), now, &paused),
        ParentState::Gone
    );
    assert_eq!(
        parent_state(None, working.first(), now, &paused),
        ParentState::Gone
    );

    // Resumed: the window is still empty, as nothing woke it.
    rig.observe(&[session("kid-a", Idle, Some("after"))]);
    rig.later(COALESCE);
    assert_eq!(rig.due(ParentState::Idle).len(), 1);
}

#[test]
fn the_message_names_each_child_and_says_nobody_typed_it() {
    let one = report_message(&[report_block(
        "0123456789abcdef",
        Some("Fix tests"),
        ReportKind::Finished,
        Some("Its last reply:\nAll green."),
    )]);
    assert!(one.starts_with("[Report from a Halterio side chat you started. Nobody typed this.]"));
    assert!(
        one.contains(
            "Side chat \"Fix tests\" (01234567), chat 0123456789abcdef, finished its turn."
        )
    );
    assert!(one.contains("Its last reply:\nAll green."));
    let two = report_message(&[
        report_block("a", None, ReportKind::NeedsInput, None),
        report_block("b", None, ReportKind::Failed, None),
    ]);
    assert!(two.starts_with("[Reports from 2 Halterio side chats"));
    assert!(two.contains("respond_to_input"));
    assert_eq!(truncate("héllo wörld", 5), "héllo…");
}

#[test]
fn a_reported_result_replaces_the_last_reply() {
    use halterio_doc::{
        MessageRole, MessageStatus, ResultArtifacts, ResultReport, SessionMessageEntry,
    };
    let message = |id: &str, role: MessageRole, text: &str| SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: "t".into(),
            text: text.into(),
        }],
        created_at: 1,
        device_id: "dev".into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    };
    let mut entries = vec![
        message("u1", MessageRole::User, "Write notes.txt"),
        message("a1", MessageRole::Assistant, "Done, wrote it."),
    ];
    assert_eq!(
        news(&entries, ReportKind::Finished).as_deref(),
        Some("Its last reply:\nDone, wrote it.")
    );
    assert_eq!(news(&entries, ReportKind::Failed), None);
    let result = ResultReport::validate(
        "blocked",
        "Needs the API name.",
        ResultArtifacts {
            branch: Some("halterio/notes".into()),
            files: (0..22).map(|i| format!("f{i}.rs")).collect(),
            pr_url: Some("https://github.com/o/r/pull/9".into()),
            notes: Some("Ask the person.".into()),
        },
    )
    .unwrap();
    entries.push(result.entry("result:1", 2, "dev"));
    let text = news(&entries, ReportKind::Finished).unwrap();
    assert!(text.starts_with("Its result: blocked\nNeeds the API name.\nBranch: halterio/notes\nPull request: https://github.com/o/r/pull/9\nFiles: f0.rs, f1.rs"), "{text}");
    assert!(
        text.contains("f19.rs and 2 more\nNotes: Ask the person."),
        "{text}"
    );
    // A failure after reporting still carries the result.
    assert!(
        news(&entries, ReportKind::Failed)
            .unwrap()
            .starts_with("Its result: blocked")
    );
    // The next task's report doesn't reuse the old result.
    entries.push(message("u2", MessageRole::User, "Now tests"));
    entries.push(message("a2", MessageRole::Assistant, "Tests added."));
    assert_eq!(
        news(&entries, ReportKind::Finished).as_deref(),
        Some("Its last reply:\nTests added.")
    );
}

/// DAN-118: a side chat refused for its access level tells its parent the
/// level is the person's call, so the parent doesn't restart it wider.
#[test]
fn a_level_refusal_tells_the_parent_to_leave_the_level_to_the_person() {
    use halterio_doc::{MessageRole, MessageStatus, SessionMessageEntry};
    let message = |id: &str, role: MessageRole, part: MessagePart| SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![part],
        created_at: 1,
        device_id: "dev".into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    };
    let refusal = halterio_proto::run_errors::level_refused(
        "Claude Code’s sandbox doesn’t run on Windows",
        "Read only",
        &[],
    );
    let mut entries = vec![
        message(
            "u1",
            MessageRole::User,
            MessagePart::Text {
                id: "t".into(),
                text: "Inventory the portal, read only".into(),
            },
        ),
        message(
            "a1",
            MessageRole::Assistant,
            MessagePart::Error {
                id: "e0".into(),
                message: refusal.clone(),
            },
        ),
    ];
    let text = news(&entries, ReportKind::Failed).unwrap();
    assert!(text.starts_with(&format!("Error: {refusal}\n")), "{text}");
    assert!(
        text.contains("Don’t start it again at another level yourself"),
        "{text}"
    );
    // Any other failure reads as before.
    entries[1].parts = vec![MessagePart::Error {
        id: "e0".into(),
        message: "Claude is overloaded".into(),
    }];
    assert_eq!(news(&entries, ReportKind::Failed), None);
}

/// O7: a grandchild reports to the side chat that started it, never to the
/// root; that side chat's own turn then reports to the root.
#[test]
fn a_grandchild_reports_one_level_up_only() {
    let mut rig = Rig::new();
    let later = rig.started + chrono::Duration::seconds(2);
    rig.chats.push(chat("grand", Some("kid-a"), later));
    rig.observe(&[
        session("grand", Working, None),
        session("kid-a", Working, None),
    ]);
    rig.observe(&[
        session("grand", Idle, Some("g1")),
        session("kid-a", Working, None),
    ]);
    rig.later(COALESCE);
    // kid-a is the one working: the report waits for its turn, and the root
    // hears nothing.
    assert_eq!(rig.due(ParentState::Busy), []);
    assert_eq!(
        rig.due(ParentState::Idle),
        [(
            "kid-a".to_owned(),
            vec![("grand".to_owned(), ReportKind::Finished)]
        )]
    );
    rig.observe(&[
        session("grand", Idle, Some("g1")),
        session("kid-a", Idle, Some("a1")),
    ]);
    rig.later(COALESCE);
    assert_eq!(
        rig.due(ParentState::Idle),
        [(
            "parent".to_owned(),
            vec![("kid-a".to_owned(), ReportKind::Finished)]
        )]
    );
}

#[test]
fn a_report_driven_turn_still_belongs_to_the_parent() {
    let run = |prompt: &str, agent: Option<&str>, at: i64| halterio_doc::SessionCommandEntry {
        id: format!("cmd-{at}"),
        payload: SessionCommandPayload::Run {
            request: RunRequest {
                account: None,
                prompt: prompt.into(),
                harness: None,
                model: None,
                reasoning: None,
                model_options: Default::default(),
                cwd: "/repo".into(),
                sandbox: SandboxLevel::WorkspaceWrite,
                auto_approve: false,
                resume: None,
                attachments: Vec::new(),
                worktree: None,
                mcp: None,
                env: Default::default(),
            },
            message_id: format!("m-{at}"),
        },
        issued_by: DEVICE.into(),
        issued_at: at,
        based_on: None,
        expires_at: None,
        status: SessionCommandStatus::Applied,
        resolution: None,
        agent: agent.map(|chat| halterio_proto::mesh::AgentOrigin {
            device_id: DEVICE.into(),
            chat_id: Some(chat.into()),
        }),
    };
    let one = report_message(&["Side chat grand finished its turn.".into()]);
    let two = report_message(&["a".into(), "b".into()]);
    assert!(is_report(&one) && is_report(&two));
    assert!(is_report(&format!("{one}{SIDE_PARENT_TAIL}")));
    assert!(!is_report(
        "[Reports from many Halterio side chats you started. Nobody typed this.]"
    ));
    assert!(!is_report("Please write the report"));
    let parent_then_report = [run("Do the task", Some("parent"), 1), run(&one, None, 2)];
    assert_eq!(driver(&parent_then_report), Some("parent"));
    let person_after = [
        run("Do the task", Some("parent"), 1),
        run("Actually stop", None, 3),
    ];
    assert_eq!(driver(&person_after), None);
}

#[test]
fn with_nothing_pending_the_loop_sleeps_until_a_child_could_go_stale() {
    let mut rig = Rig::new();
    let at = rig.at;
    let now = Utc::now();
    let chats = rig.chats.clone();
    let by_id = index(&chats);
    // Idle children: nothing to look at until a watch fires.
    let idle = [session("kid-a", Idle, None), session("kid-b", Idle, None)];
    rig.observe(&idle);
    assert!(rig.tracker.pending.is_empty());
    assert_eq!(
        rig.tracker.next_wake(&idle, &by_id, false, now, at),
        at + IDLE_FALLBACK
    );
    // A new child whose first Run may still be rejected: polled.
    assert_eq!(
        rig.tracker.next_wake(&idle, &by_id, true, now, at),
        at + START_POLL
    );
    // A working child last refreshed 30 s ago goes stale 15 s from now.
    let mut working = session("kid-a", Working, None);
    working.updated_at = now - chrono::Duration::seconds(30);
    let rows = [working.clone()];
    let wake = rig.tracker.next_wake(&rows, &by_id, false, now, at);
    let expected = Duration::from_millis((SESSION_STALE_MS + 1 - 30_000) as u64);
    assert!(
        wake >= at + expected - Duration::from_millis(5) && wake <= at + expected,
        "{:?}",
        wake - at
    );
    // A row of a top-level chat isn't a child: no deadline from it.
    let mut top = working;
    top.chat_id = "parent".into();
    assert_eq!(
        rig.tracker.next_wake(&[top], &by_id, false, now, at),
        at + IDLE_FALLBACK
    );
    // A pending report: looked at every tick.
    rig.observe(&[session("kid-b", Idle, Some("b1"))]);
    assert!(!rig.tracker.pending.is_empty());
    assert_eq!(
        rig.tracker.next_wake(&idle, &by_id, false, now, at),
        at + TICK
    );
}
