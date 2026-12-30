use super::*;

/// Every refusal, with these names in it.
fn all(name: &str, text: &str) -> Vec<ContinuationRefusal> {
    use ContinuationRefusal as R;
    let codex = HarnessId::Codex;
    vec![
        R::same_computer(),
        R::source_offline(name),
        R::source_too_old(name),
        R::not_its_own_session(),
        R::waiting_for_answer(),
        R::working(),
        R::queued_message(),
        R::watching(text),
        R::active_goal(),
        R::about_to_retry(),
        R::fixing_checks(u64::MAX),
        R::side_chat_working(),
        R::automation_messages(text),
        R::nothing_yet(),
        R::folder_gone(),
        R::not_git(),
        R::no_commits(),
        R::git_in_progress("cherry-pick"),
        R::uncommitted(1, PushBy::Agent),
        R::uncommitted(usize::MAX, PushBy::Agent),
        R::uncommitted_while_shared(text),
        R::folder_not_committed(),
        R::no_origin(),
        R::origin_unreachable(name),
        R::not_pushed(None, 4, PushBy::Agent),
        R::not_pushed(Some(text), 1, PushBy::Agent),
        R::not_pushed(Some(text), u64::MAX, PushBy::Agent),
        R::checkout_unreadable(text),
        R::target_offline(name),
        R::cloud_computer(crate::cloud_chats::CLOUD_COMPUTER_NOT_CONNECTED),
        R::target_too_old(name),
        R::not_allowed_there(name),
        R::not_allowed_on_source(name),
        R::agent_not_installed(codex, name),
        R::agent_turned_off(HarnessId::Opencode, name),
        R::agent_turned_off(HarnessId::OhMyPi, name),
        R::agent_signed_out(codex, name),
        R::agent_unknown(HarnessId::ClaudeCode, name),
        R::level_not_held(codex, SandboxLevel::ReadOnly, name, false),
        R::level_not_held(
            HarnessId::Antigravity,
            SandboxLevel::WorkspaceWrite,
            name,
            true,
        ),
        R::not_on_github(name),
        R::clone_failed(name, text),
        R::fetch_failed(name, text),
        R::commit_not_found(name, &"a1b2c3d4".repeat(5)),
        R::worktree_failed(&"a1b2c3d4".repeat(5), name, text),
        R::start_failed(name, text),
        R::unfinished(name),
        R::already_continuing(),
        R::checkout_changed(),
        R::run_changed(),
        R::still_getting_project(name),
        R::newer_there(name),
    ]
}

/// One line, a capital first, a full stop, and short enough that the apps
/// keep it as written, however long or odd the names in it are.
#[test]
fn every_sentence_is_one_short_line() {
    let long_name = "Studio ".repeat(60);
    let long_text = "a very long title that goes on ".repeat(60);
    for (name, text) in [
        ("Studio", "Fix login"),
        ("iMac", "fatal: unable to access\n"),
        ("", "x"),
        (" a\nname\r\nwith\tlines ", "one\ntwo\nthree"),
        (long_name.as_str(), long_text.as_str()),
    ] {
        let messages = all(name, text)
            .into_iter()
            .map(|refusal| refusal.message)
            .chain([not_linked(name), AGENT_CANT_PUSH.to_owned()]);
        for message in messages {
            let chars = message.chars().count();
            assert!(chars < MAX_SENTENCE_CHARS, "{chars}: {message}");
            assert!(!message.contains(['\n', '\r', '\t']), "{message:?}");
            assert!(!message.contains("  "), "{message:?}");
            assert!(message.starts_with(char::is_uppercase), "{message}");
            assert!(message.ends_with(['.', '…']), "{message}");
            // Curly quotes in our own words; Cloud's older text has its own.
            if message != crate::cloud_chats::CLOUD_COMPUTER_NOT_CONNECTED {
                assert!(!message.contains(['\'', '"']), "{message}");
            }
        }
    }
}

/// The list above is all of them: each code has a sentence.
#[test]
fn every_code_is_covered_and_reads_back() {
    use RefusalCode::*;
    let codes = [
        SameComputer,
        SourceOffline,
        SourceTooOld,
        NotItsOwnSession,
        WaitingForAnswer,
        Working,
        QueuedMessage,
        Watching,
        ActiveGoal,
        AboutToRetry,
        FixingChecks,
        SideChatWorking,
        AutomationMessages,
        NothingYet,
        FolderGone,
        NotGit,
        NoCommits,
        GitInProgress,
        Uncommitted,
        UncommittedWhileShared,
        FolderNotCommitted,
        NoOrigin,
        OriginUnreachable,
        NotPushed,
        TargetOffline,
        CloudComputer,
        TargetTooOld,
        NotAllowedThere,
        AgentNotInstalled,
        AgentTurnedOff,
        AgentSignedOut,
        AgentUnknown,
        LevelNotHeld,
        NotOnGithub,
        CloneFailed,
        FetchFailed,
        CommitNotFound,
        CheckoutUnreadable,
        Unfinished,
        WorktreeFailed,
        StartFailed,
        AlreadyContinuing,
        CheckoutChanged,
        RunChanged,
        StillGettingProject,
        NewerThere,
    ];
    let refusals = all("Studio", "Fix login");
    for code in codes {
        assert!(
            refusals.iter().any(|refusal| refusal.code == code),
            "{code:?}"
        );
    }
    for refusal in refusals {
        assert!(codes.contains(&refusal.code), "{refusal:?}");
        let json = serde_json::to_value(&refusal).unwrap();
        assert_eq!(
            serde_json::from_value::<ContinuationRefusal>(json).unwrap(),
            refusal
        );
    }
    let newer: ContinuationRefusal =
        serde_json::from_value(serde_json::json!({ "code": "tooTired", "message": "No." }))
            .unwrap();
    assert_eq!((newer.code, newer.push), (Unknown, None));
}

#[test]
fn the_sentences_name_what_is_missing() {
    use ContinuationRefusal as R;
    for (refusal, text) in [
        (
            R::source_too_old("Mac mini"),
            "Mac mini’s Halterio is too old to continue sessions elsewhere. Update it, then try again.",
        ),
        (
            R::target_too_old("iMac"),
            "The computer “iMac”’s Halterio is too old to continue sessions. Update it, then try again.",
        ),
        (
            R::agent_signed_out(HarnessId::Codex, "Studio"),
            "Codex isn’t signed in on Studio. Sign in there, then try again.",
        ),
        (
            R::level_not_held(HarnessId::Codex, SandboxLevel::ReadOnly, "Studio", false),
            "Codex can’t hold Read only on Studio. Change this session’s access, or pick another computer.",
        ),
        (
            R::uncommitted(3, PushBy::Agent),
            "This checkout has uncommitted changes in 3 files. Commit and push them first.",
        ),
        (
            R::not_pushed(Some("main"), 1, PushBy::Agent),
            "Branch main has 1 commit that isn’t on origin yet. Push it first.",
        ),
        (
            R::not_pushed(Some("main"), 2, PushBy::Agent),
            "Branch main has 2 commits that aren’t on origin yet. Push them first.",
        ),
        (
            R::commit_not_found("Studio", "a1b2c3d4e5f6"),
            "Studio fetched this project, but commit a1b2c3d isn’t there.",
        ),
    ] {
        assert_eq!(refusal.message, text);
    }
}

#[test]
fn a_reason_is_gits_own_line_without_credentials() {
    let refusal = ContinuationRefusal::clone_failed(
        "Studio",
        "git: Cloning into 'app'...\nremote: Not here.\nfatal: unable to access 'https://user:ghp_token@github.com/acme/app.git/': no\n",
    );
    assert_eq!(
        refusal.message,
        "Studio doesn’t have this project and couldn’t clone it: unable to access 'https://github.com/acme/app.git/': no."
    );
    assert_eq!(
        without_userinfo("a https://t@h/x and ssh://git:s@h2/y@z"),
        "a https://h/x and ssh://h2/y@z"
    );
    // Nothing said, and too much said.
    assert!(
        ContinuationRefusal::fetch_failed("Studio", " \n")
            .message
            .ends_with("it didn’t say why.")
    );
    let long = ContinuationRefusal::fetch_failed("Studio", &"word ".repeat(200)).message;
    assert!(long.ends_with('…'), "{long}");
}

fn chat(id: &str) -> Chat {
    serde_json::from_value(serde_json::json!({
        "id": id, "deviceId": format!("dev-{id}"), "title": format!("Title {id}"),
        "archived": false, "createdAt": "2026-12-27T10:00:00Z",
    }))
    .unwrap()
}

fn link(id: &str, at: &str) -> ChatLink {
    serde_json::from_value(serde_json::json!({
        "chatId": id, "deviceId": "dev-x", "deviceName": "Studio", "title": "T", "at": at,
    }))
    .unwrap()
}

#[test]
fn a_chats_links_round_trip_and_older_rows_have_none() {
    let mut row = chat("a");
    assert_eq!((&row.continued_from, &row.continued_to), (&None, &None));
    let json = serde_json::to_value(&row).unwrap();
    assert!(json.get("continuedFrom").is_none() && json.get("continuedTo").is_none());
    row.continued_from = Some(link("b", "2026-12-27T10:00:00Z"));
    row.continued_to = Some(link("c", "2026-12-28T10:00:00Z").dismissed(Utc::now()));
    let json = serde_json::to_value(&row).unwrap();
    assert_eq!(json["continuedFrom"]["deviceName"], "Studio");
    assert!(json["continuedFrom"].get("dismissedAt").is_none());
    assert_eq!(serde_json::from_value::<Chat>(json).unwrap(), row);
    row.clear_continuation();
    assert_eq!(row, chat("a"));
}

#[test]
fn the_original_finds_its_continuation_until_dismissed() {
    let names = |id: &str| (id == "dev-new").then(|| "Studio".to_owned());
    let mut original = chat("a");
    let mut older = chat("old");
    older.continued_from = Some(link("a", "2026-12-27T10:00:00Z"));
    let mut newer = chat("new");
    newer.continued_from = Some(link("a", "2026-12-28T10:00:00Z"));
    let mut unrelated = chat("other");
    unrelated.continued_from = Some(link("zzz", "2026-12-29T10:00:00Z"));
    let known = [newer, older, unrelated, chat("plain")];

    // Never written: the newest one that continues it.
    let derived = went_on(&original, &known, names).unwrap();
    assert_eq!(
        (derived.chat_id.as_str(), derived.device_id.as_str()),
        ("new", "dev-new")
    );
    assert_eq!(
        (derived.device_name.as_str(), derived.title.as_str()),
        ("Studio", "Title new")
    );
    // Dismissed while still listed: it stays away.
    original.continued_to = Some(derived.dismissed(Utc::now()));
    assert_eq!(went_on(&original, &known, names), None);
    // Written: that one, though a newer session continues it too.
    original.continued_to = Some(link("old", "2026-12-27T10:00:00Z"));
    assert_eq!(went_on(&original, &known, names).unwrap().chat_id, "old");
    assert_eq!(went_on(&chat("plain"), &known, names), None);
}

#[test]
fn a_title_says_continued_once() {
    assert_eq!(continued_title("Fix login"), "Fix login (continued)");
    assert_eq!(
        continued_title("Fix login (continued)"),
        "Fix login (continued)"
    );
    assert_eq!(continued_title(""), "(continued)");
}

#[test]
fn a_plan_round_trips() {
    let plan = ContinuationPlan {
        chat_id: "a".into(),
        device_id: "dev-a".into(),
        device_name: "Mac mini".into(),
        title: "Fix login".into(),
        config: None,
        held_at: Some(SandboxLevel::ReadOnly),
        root: "/work/app".into(),
        cwd: "/work/app/web".into(),
        subfolder: Some("web".into()),
        branch: None,
        commit: "a".repeat(40),
        origin_url: "https://github.com/acme/app.git".into(),
        github_repo: Some("acme/app".into()),
        pull_request: Some(42),
        submodules: true,
        hidden_edits: 2,
    };
    let json = serde_json::to_value(&plan).unwrap();
    assert_eq!(json["heldAt"], "read-only");
    assert_eq!(
        serde_json::from_value::<ContinuationPlan>(json).unwrap(),
        plan
    );

    // No settings of its own, and held to a level.
    let runs = plan.runs_as();
    assert_eq!(
        (runs.harness, runs.sandbox),
        (HarnessId::ClaudeCode, SandboxLevel::ReadOnly)
    );

    // A Cloud computer reads GitHub through the https address only.
    let ssh = ContinuationPlan {
        origin_url: "git@github-work:acme/app.git".into(),
        ..plan
    };
    let origin = |plan: &ContinuationPlan, cloud| plan.for_target(cloud).map(|ask| ask.origin_url);
    assert_eq!(origin(&ssh, false).as_ref(), Some(&ssh.origin_url));
    assert_eq!(
        origin(&ssh, true).as_deref(),
        Some("https://github.com/acme/app.git")
    );
    let elsewhere = ContinuationPlan {
        github_repo: None,
        ..ssh
    };
    assert_eq!(origin(&elsewhere, true), None);
}

#[test]
fn an_answer_is_its_result_or_a_refusal_and_never_both_by_mistake() {
    type Answer = ContinuationAnswer<StartChatContinuationResponse>;
    let refusal = ContinuationRefusal::working();
    // The result's one field is optional, so it would read a refusal as
    // “there is no such session”.
    let json = serde_json::to_value(Answer::from(Err(refusal.clone()))).unwrap();
    assert_eq!(json["refusal"]["code"], "working");
    let read: Answer = serde_json::from_value(json).unwrap();
    assert_eq!(read.into_result(), Err(refusal));

    let none = Answer::from(Ok(StartChatContinuationResponse::default()));
    let json = serde_json::to_value(none).unwrap();
    assert_eq!(json, serde_json::json!({}));
    let read: Answer = serde_json::from_value(json).unwrap();
    assert_eq!(read.into_result().unwrap().chat, None);
}

#[test]
fn an_agent_halterio_doesnt_sign_in_to_is_named_too() {
    let said = ContinuationRefusal::agent_not_installed(HarnessId::OhMyPi, "Studio").message;
    assert!(said.contains("oh-my-pi"), "{said}");
}

/// Through another computer only an error's text arrives.
#[test]
fn a_failed_call_is_read_from_its_words() {
    use CallFailure as F;
    for (error, failure) in [
        ("transport: Studio is offline (Direct Link)", F::Lost),
        ("connection closed", F::Lost),
        (
            "cannot reach device x: remote routing unavailable (offline)",
            F::Lost,
        ),
        (
            "transport: no reply from device x for StartChatContinuation within 180s",
            F::Late,
        ),
        ("unknown method: StartChatContinuation", F::TooOld),
        (
            "StartChatContinuation is not available to paired devices",
            F::TooOld,
        ),
        (
            "forbidden: StartChatContinuation needs the drive scope",
            F::NotAllowed,
        ),
        (
            "transport: Studio no longer accepts this computer",
            F::NotAllowed,
        ),
        ("bad params: missing field `chatId`", F::BadParams),
        ("the disk is full", F::Other),
        ("the last connection closed badly", F::Other),
    ] {
        assert_eq!(F::of(error), failure, "{error}");
    }
}

#[test]
fn what_was_shown_covers_the_same_agent_with_no_more_access() {
    use SandboxLevel::*;
    let runs = |harness, sandbox| RunsAs { harness, sandbox };
    let shown = runs(HarnessId::Codex, WorkspaceWrite);
    assert!(shown.covers(shown));
    assert!(shown.covers(runs(HarnessId::Codex, ReadOnly)));
    assert!(!shown.covers(runs(HarnessId::Codex, DangerFullAccess)));
    assert!(!shown.covers(runs(HarnessId::ClaudeCode, ReadOnly)));
}
