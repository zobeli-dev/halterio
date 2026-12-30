use super::*;
use crate::shell::copy_project::tests::{FakeEngine, device, shell};
use halterio_proto::Chat;

type Window = gpui::WindowHandle<Shell>;

pub(in crate::shell) fn chat(value: serde_json::Value) -> Chat {
    let mut row = serde_json::json!({
        "id": "main", "deviceId": "here", "title": "Fix login",
        "archived": false, "createdAt": "2026-12-01T00:00:00Z",
    });
    for (key, value) in value.as_object().unwrap() {
        row[key] = value.clone();
    }
    serde_json::from_value(row).unwrap()
}

fn plan() -> ContinuationPlan {
    serde_json::from_value(serde_json::json!({
        "chatId": "main", "deviceId": "here", "deviceName": "Mac mini",
        "title": "Fix login",
        "config": { "harness": "codex", "model": "gpt-5", "sandbox": "danger-full-access" },
        "root": "/work/app", "cwd": "/work/app", "subfolder": "",
        "branch": "fix-login", "commit": "a1b2c3d4e5f6",
        "originUrl": "https://github.com/acme/app.git",
    }))
    .unwrap()
}

fn refusal(code: RefusalCode, push: Option<PushBy>) -> ContinuationRefusal {
    ContinuationRefusal {
        code,
        message: "Because.".into(),
        push,
    }
}

fn refused(code: RefusalCode) -> serde_json::Value {
    serde_json::json!({ "refusal": refusal(code, None) })
}

fn done(linked: bool) -> serde_json::Value {
    serde_json::json!({
        "chat": chat(serde_json::json!({
            "id": "there", "deviceId": "studio", "title": "Fix login (continued)",
            "continuedFrom": {
                "chatId": "main", "deviceId": "here", "deviceName": "Mac mini",
                "title": "Fix login", "at": "2026-12-02T00:00:00Z",
            },
        })),
        "linked": linked,
        "linkAgain": !linked,
    })
}

/// The dialog on "main", past its checks.
fn picking(window: Window, engine: &mut FakeEngine, cx: &mut gpui::TestAppContext) {
    open(window, serde_json::json!({}), cx);
    let settle = engine.take(methods::CONTINUE_CHAT, cx);
    engine.reply(&settle[0], refused(RefusalCode::SameComputer));
    let look = engine.take(methods::PREPARE_CHAT_CONTINUATION, cx);
    engine.reply(
        &look[0],
        serde_json::json!({ "plan": plan(), "entries": [] }),
    );
    cx.run_until_parked();
}

fn open(window: Window, row: serde_json::Value, cx: &mut gpui::TestAppContext) {
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                state.chats = vec![chat(row)];
                for device in &mut state.devices {
                    device.last_seen_at = Some(Utc::now());
                }
            });
            shell.open_continue_chat("main", cx);
        })
        .unwrap();
}

/// The whole window, past its splash and gates, to draw and click in.
pub(in crate::shell) fn drawn(
    window: Window,
    cx: &mut gpui::TestAppContext,
) -> gpui::VisualTestContext {
    window
        .update(cx, |shell, _, _| {
            shell.debug_gate = Some(GatePhase::Ready);
            shell.splash = SplashPhase::Gone;
            shell.reduced_motion = true;
        })
        .unwrap();
    let cx = gpui::VisualTestContext::from_window(window.into(), cx);
    cx.simulate_resize(gpui::size(px(1200.0), px(800.0)));
    cx.run_until_parked();
    cx
}

/// Continue on Studio, which has asked the engine for it.
fn submitted(
    window: Window,
    engine: &mut FakeEngine,
    cx: &mut gpui::TestAppContext,
) -> serde_json::Value {
    picking(window, engine, cx);
    window
        .update(cx, |shell, _, cx| {
            shell.step_continue_target(true, cx);
            shell.submit_continue_chat(false, cx);
        })
        .unwrap();
    let mut asked = engine.take(methods::CONTINUE_CHAT, cx);
    assert_eq!(asked.len(), 1);
    asked.remove(0)
}

fn dialog<T>(
    window: Window,
    cx: &mut gpui::TestAppContext,
    read: impl FnOnce(Option<&ContinueDialog>) -> T,
) -> T {
    window
        .update(cx, |shell, _, _| read(shell.continue_chat.as_ref()))
        .unwrap()
}

#[test]
fn every_refusal_has_the_button_that_helps() {
    use RefusalCode as C;
    let try_again = [
        C::SameComputer,
        C::SourceOffline,
        C::SourceTooOld,
        C::NotItsOwnSession,
        C::WaitingForAnswer,
        C::QueuedMessage,
        C::Watching,
        C::ActiveGoal,
        C::AboutToRetry,
        C::FixingChecks,
        C::SideChatWorking,
        C::AutomationMessages,
        C::NothingYet,
        C::FolderGone,
        C::NotGit,
        C::NoCommits,
        C::GitInProgress,
        C::UncommittedWhileShared,
        C::FolderNotCommitted,
        C::NoOrigin,
        C::OriginUnreachable,
        C::TargetOffline,
        C::CloudComputer,
        C::TargetTooOld,
        C::NotAllowedThere,
        C::AgentNotInstalled,
        C::AgentTurnedOff,
        // Signing in there isn't this computer's to do.
        C::AgentSignedOut,
        C::AgentUnknown,
        C::LevelNotHeld,
        C::NotOnGithub,
        C::CloneFailed,
        C::FetchFailed,
        C::CommitNotFound,
        C::CheckoutUnreadable,
        C::WorktreeFailed,
        C::StartFailed,
        C::AlreadyContinuing,
        C::CheckoutChanged,
        C::RunChanged,
        C::StillGettingProject,
        C::NewerThere,
        C::Unknown,
    ];
    for code in try_again {
        assert_eq!(
            help_for(&refusal(code, None), false),
            [Help::TryAgain],
            "{code:?}"
        );
    }
    assert_eq!(
        help_for(&refusal(C::AgentSignedOut, None), true),
        [Help::SignIn]
    );
    assert_eq!(help_for(&refusal(C::Working, None), false), [Help::Stop]);
    assert_eq!(
        help_for(&refusal(C::Unfinished, None), false),
        [Help::ContinueAnyway, Help::TryAgain]
    );
    for code in [C::Uncommitted, C::NotPushed] {
        for push in [PushBy::Agent, PushBy::AgentInSharedFolder] {
            assert_eq!(
                help_for(&refusal(code, Some(push)), false),
                [Help::AskToPush(push)]
            );
        }
        // Not this session's agent: the person pushes, and looks again.
        let person = refusal(code, Some(PushBy::Person));
        assert_eq!(help_for(&person, false), [Help::TryAgain]);
        assert_eq!(refusal_copy(&person), format!("Because. {AGENT_CANT_PUSH}"));
    }
    assert_eq!(Help::SignIn.label("Studio"), "Sign in on Studio");
}

#[test]
fn a_shared_folder_changes_what_the_agent_is_asked() {
    assert!(push_prompt(PushBy::Agent).contains("make a new branch first"));
    let shared = push_prompt(PushBy::AgentInSharedFolder);
    assert!(shared.contains("don’t switch branches"));
    assert!(shared.contains("ask me before you commit changes that aren’t yours"));
    assert!(!shared.contains("make a new branch"));
}

#[test]
fn the_dialog_says_what_starts_there_and_what_will_be_different() {
    let mut plan = plan();
    assert_eq!(
        plan_copy(&plan),
        "Starts a new session there with this conversation, on commit a1b2c3d in a new branch and worktree. This session stays as it is."
    );
    assert_eq!(notes(&plan).len(), 1, "only what stays here");
    plan.pull_request = Some(42);
    plan.submodules = true;
    plan.hidden_edits = 1;
    let said = notes(&plan);
    assert_eq!(
        said[0],
        "Pushing from the new session won’t update pull request #42."
    );
    assert_eq!(said[1], "Submodules will be empty there.");
    assert_eq!(
        said[2],
        "Git is set to ignore changes in 1 file here. It may be different there."
    );
    plan.hidden_edits = 2;
    assert!(notes(&plan)[2].contains("2 files here. They may"));

    assert_eq!(
        runs_copy(&plan, "Studio"),
        "Runs Codex with Full access on Studio."
    );
    // The level it really runs at.
    plan.held_at = Some(SandboxLevel::ReadOnly);
    assert_eq!(
        runs_copy(&plan, "Studio"),
        "Runs Codex with Read only on Studio."
    );
    assert_eq!(
        outside_copy(&plan, "Studio"),
        "Studio isn’t on your Halterio account. Whoever uses it can read this conversation, and it runs on their Codex sign-in."
    );
}

#[test]
fn the_list_has_the_persons_other_computers() {
    let now = Utc::now();
    let mut state = AppState::default();
    state.local_device_id = Some("here".into());
    let seen = |id: &str, platform: &str, capabilities: &[&str]| {
        let mut device = device(id, platform, capabilities);
        device.last_seen_at = Some(now);
        device
    };
    state.devices = vec![
        device("asleep-pc", "windows", &[]),
        seen("studio", "macos", &[capabilities::DIRECT_LINK_HOST]),
        seen("laptop", "macos", &[]),
        seen("here", "macos", &[]),
        seen("phone", "ios", &[]),
        seen("tab", "web", &[]),
    ];
    state.set_cloud_computers(
        &serde_json::from_value(serde_json::json!({ "computers": [{
            "id": "cc-1", "name": "Cloud computer", "state": "ready",
            "machine": "default", "createdAt": 0, "deviceId": "cloud-box",
        }] }))
        .unwrap(),
    );
    let listed = targets(&state, "here", now);
    let ids: Vec<_> = listed.iter().map(|target| target.id.as_str()).collect();
    assert_eq!(ids[..2], ["laptop", "studio"]);
    assert_eq!(ids.last(), Some(&"asleep-pc"));
    assert!(!ids.contains(&"phone") && !ids.contains(&"tab") && !ids.contains(&"here"));

    let get = |id: &str| listed.iter().find(|target| target.id == id).unwrap();
    assert!(!get("laptop").off && !get("laptop").outside_account);
    assert!(get("studio").outside_account);
    assert!(get("asleep-pc").off);
    assert_eq!(get("asleep-pc").detail, "Offline");
    let cloud = listed
        .iter()
        .find(|target| target.computer_id.as_deref() == Some("cc-1"))
        .unwrap();
    assert!(!cloud.outside_account);
    assert_eq!(cloud.glyph, icons::CLOUD);

    // A session of another computer can come here.
    let from_studio = targets(&state, "studio", now);
    assert!(from_studio.iter().any(|target| target.id == "here"));
    assert!(from_studio.iter().all(|target| target.id != "studio"));
}

#[gpui::test]
fn only_a_session_of_its_own_offers_it(cx: &mut gpui::TestAppContext) {
    let (window, _dir, _engine) = shell(cx);
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                state.chats = vec![
                    chat(serde_json::json!({})),
                    chat(serde_json::json!({ "id": "side", "parentChatId": "main" })),
                    chat(serde_json::json!({ "id": "bug" })),
                ];
                state.sidebar_preferences.hive = vec![
                    serde_json::from_value(serde_json::json!({
                        "sessionId": "bug", "species": "bee", "createdAt": Utc::now(),
                    }))
                    .unwrap(),
                ];
            });
            assert!(shell.can_continue_elsewhere("main", cx));
            assert!(!shell.can_continue_elsewhere("side", cx));
            assert!(!shell.can_continue_elsewhere("bug", cx));
            assert!(!shell.can_continue_elsewhere("gone", cx));
        })
        .unwrap();
}

#[gpui::test]
fn a_session_continues_and_opens_before_its_row_arrives(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    open(window, serde_json::json!({}), cx);
    // First an earlier attempt, without naming a computer.
    let settle = engine.take(methods::CONTINUE_CHAT, cx);
    assert_eq!(settle.len(), 1);
    assert_eq!(settle[0]["params"]["chatId"], "main");
    assert!(settle[0]["params"].get("toDeviceId").is_none());
    assert_ne!(settle[0]["params"]["startOver"], true);
    engine.reply(&settle[0], refused(RefusalCode::SameComputer));
    let look = engine.take(methods::PREPARE_CHAT_CONTINUATION, cx);
    assert_eq!(look[0]["params"]["history"], false);
    // The session is on this computer: no routing.
    assert!(look[0]["params"].get("targetDeviceId").is_none());
    engine.reply(
        &look[0],
        serde_json::json!({ "plan": plan(), "entries": [] }),
    );
    cx.run_until_parked();

    // Nothing is picked for the person.
    window
        .update(cx, |shell, _, cx| {
            assert_eq!(shell.continue_chat.as_ref().unwrap().phase, Phase::Picking);
            shell.submit_continue_chat(false, cx);
        })
        .unwrap();
    assert!(engine.take(methods::CONTINUE_CHAT, cx).is_empty());
    window
        .update(cx, |shell, _, cx| {
            shell.step_continue_target(true, cx);
            shell.submit_continue_chat(false, cx);
            // A second click asks once.
            shell.submit_continue_chat(false, cx);
        })
        .unwrap();
    let asked = engine.take(methods::CONTINUE_CHAT, cx);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["params"]["toDeviceId"], "studio");
    // What the dialog said it runs as.
    assert_eq!(
        asked[0]["params"]["shown"],
        serde_json::json!({ "harness": "codex", "sandbox": "danger-full-access" })
    );

    engine.reply(&asked[0], done(true));
    cx.run_until_parked();
    window
        .update(cx, |shell, _, cx| {
            assert!(shell.continue_chat.is_none());
            shell.state.update(cx, |state, _| {
                assert_eq!(state.selected_chat.as_deref(), Some("there"));
                // The list from before the new row reached this computer.
                state.apply_chats(vec![chat(serde_json::json!({}))]);
                assert_eq!(state.selected_chat.as_deref(), Some("there"));
            });
            assert!(crate::toast::messages(cx).is_empty());
        })
        .unwrap();
}

#[gpui::test]
fn a_session_on_another_computer_is_checked_there(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    open(window, serde_json::json!({ "deviceId": "studio" }), cx);
    let settle = engine.take(methods::CONTINUE_CHAT, cx);
    // This computer's engine runs it, wherever the session is.
    assert!(settle[0]["params"].get("targetDeviceId").is_none());
    engine.reply(&settle[0], refused(RefusalCode::SameComputer));
    let look = engine.take(methods::PREPARE_CHAT_CONTINUATION, cx);
    assert_eq!(look[0]["params"]["targetDeviceId"], "studio");
}

#[gpui::test]
fn an_attempt_that_had_finished_just_opens(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    open(window, serde_json::json!({}), cx);
    let settle = engine.take(methods::CONTINUE_CHAT, cx);
    // Made, but the original couldn't be marked.
    engine.reply(&settle[0], done(false));
    assert!(
        engine
            .take(methods::PREPARE_CHAT_CONTINUATION, cx)
            .is_empty()
    );
    window
        .update(cx, |shell, _, cx| {
            assert!(shell.continue_chat.is_none());
            assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("there"));
            assert_eq!(crate::toast::messages(cx), [not_linked("studio")]);
        })
        .unwrap();
    // Try again only marks the original, and says nothing once it did.
    let (label, run) = cx.update(|cx| crate::toast::last_action(cx).unwrap());
    assert_eq!(label, "Try again");
    cx.update_window(window.into(), |_, window, cx| run(window, cx))
        .unwrap();
    let again = engine.take(methods::CONTINUE_CHAT, cx);
    assert_eq!(again.len(), 1);
    assert_eq!(again[0]["params"]["chatId"], "main");
    assert!(again[0]["params"].get("toDeviceId").is_none());
    engine.reply(&again[0], done(true));
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(crate::toast::messages(cx).len(), 1, "no second toast"));
}

#[gpui::test]
fn an_unfinished_attempt_can_be_given_up(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    open(window, serde_json::json!({}), cx);
    let settle = engine.take(methods::CONTINUE_CHAT, cx);
    engine.reply(&settle[0], refused(RefusalCode::Unfinished));
    cx.run_until_parked();
    let help = dialog(window, cx, |dialog| dialog.unwrap().help());
    assert_eq!(help, [Help::ContinueAnyway, Help::TryAgain]);
    window
        .update(cx, |shell, _, cx| shell.help_continue_chat(help[0], cx))
        .unwrap();
    let again = engine.take(methods::CONTINUE_CHAT, cx);
    assert_eq!(again[0]["params"]["startOver"], true);
}

#[gpui::test]
fn a_refusal_about_the_computer_keeps_the_list(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    let asked = submitted(window, &mut engine, cx);
    engine.reply(&asked, refused(RefusalCode::CloneFailed));
    cx.run_until_parked();
    dialog(window, cx, |dialog| {
        let dialog = dialog.unwrap();
        assert!(dialog.plan.is_some() && dialog.picked.is_some());
        assert_eq!(dialog.help(), [Help::TryAgain]);
    });
    // Try again: the same computer.
    window
        .update(cx, |shell, _, cx| {
            shell.help_continue_chat(Help::TryAgain, cx)
        })
        .unwrap();
    let again = engine.take(methods::CONTINUE_CHAT, cx);
    assert_eq!(again[0]["params"]["toDeviceId"], "studio");
    // Now the session itself changed: from its checks again.
    engine.reply(&again[0], refused(RefusalCode::Uncommitted));
    cx.run_until_parked();
    dialog(window, cx, |dialog| assert!(dialog.unwrap().plan.is_none()));
}

#[gpui::test]
fn sign_in_shows_only_where_this_computer_may(cx: &mut gpui::TestAppContext) {
    for (scopes, help) in [
        (serde_json::json!(["observe", "drive"]), Help::TryAgain),
        (
            serde_json::json!(["observe", "drive", "admin"]),
            Help::SignIn,
        ),
    ] {
        let (window, _dir, mut engine) = shell(cx);
        let asked = submitted(window, &mut engine, cx);
        engine.reply(&asked, refused(RefusalCode::AgentSignedOut));
        let hosts = engine.take(methods::LIST_REMOTE_HOSTS, cx);
        assert_eq!(hosts.len(), 1);
        engine.reply(
            &hosts[0],
            serde_json::json!({ "hosts": [
                { "id": "studio", "name": "Studio", "fingerprint": "ab", "state": "connected", "scopes": scopes },
            ] }),
        );
        cx.run_until_parked();
        assert_eq!(dialog(window, cx, |dialog| dialog.unwrap().help()), [help]);
    }
}

#[gpui::test]
fn closing_the_dialog_leaves_it_to_a_toast(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    let asked = submitted(window, &mut engine, cx);
    window
        .update(cx, |shell, _, cx| shell.close_continue_chat(cx))
        .unwrap();
    engine.reply(&asked, done(true));
    cx.run_until_parked();
    let run = window
        .update(cx, |shell, _, cx| {
            // It doesn't take the person away from what they do now.
            assert_ne!(shell.state.read(cx).selected_chat.as_deref(), Some("there"));
            assert_eq!(
                crate::toast::messages(cx),
                ["“Fix login” continues on studio"]
            );
            let (label, run) = crate::toast::last_action(cx).unwrap();
            assert_eq!(label, "Open");
            run
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| run(window, cx))
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |shell, _, cx| {
            assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("there"));
        })
        .unwrap();
}

#[gpui::test]
fn a_refusal_after_closing_is_told_too(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    let asked = submitted(window, &mut engine, cx);
    window
        .update(cx, |shell, _, cx| shell.close_continue_chat(cx))
        .unwrap();
    engine.reply(&asked, refused(RefusalCode::CloneFailed));
    cx.run_until_parked();
    window
        .update(cx, |_, _, cx| {
            assert_eq!(crate::toast::messages(cx), ["Because."]);
            assert_eq!(crate::toast::last_action(cx).unwrap().0, "Try again");
        })
        .unwrap();
}

#[gpui::test]
fn stop_asks_again_once_the_session_is_idle(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    open(window, serde_json::json!({}), cx);
    let working = |status: &str| {
        serde_json::from_value(serde_json::json!({
            "chatId": "main", "deviceId": "here", "status": status,
            "startedAt": Utc::now(), "updatedAt": Utc::now(),
        }))
        .unwrap()
    };
    let settle = engine.take(methods::CONTINUE_CHAT, cx);
    engine.reply(&settle[0], refused(RefusalCode::SameComputer));
    let look = engine.take(methods::PREPARE_CHAT_CONTINUATION, cx);
    engine.reply(&look[0], refused(RefusalCode::Working));
    cx.run_until_parked();
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, cx| {
                state.apply_sessions(vec![working("working")]);
                cx.notify();
            });
            shell.help_continue_chat(Help::Stop, cx);
        })
        .unwrap();
    let stop = engine.take(methods::QUEUE_COMMAND, cx);
    assert_eq!(stop.len(), 1);
    assert_eq!(stop[0]["params"]["chatId"], "main");
    engine.reply(&stop[0], serde_json::json!({}));
    // Told, and still at it.
    assert!(engine.take(methods::CONTINUE_CHAT, cx).is_empty());
    assert_eq!(
        dialog(window, cx, |dialog| dialog.unwrap().phase.clone()),
        Phase::Stopping
    );
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, cx| {
                state.apply_sessions(vec![working("idle")]);
                cx.notify();
            });
        })
        .unwrap();
    assert_eq!(engine.take(methods::CONTINUE_CHAT, cx).len(), 1);
}

#[gpui::test]
fn asking_the_agent_sends_the_persons_message(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    open(window, serde_json::json!({}), cx);
    window
        .update(cx, |shell, _, cx| {
            shell.help_continue_chat(Help::AskToPush(PushBy::Agent), cx);
            assert!(shell.continue_chat.is_none());
        })
        .unwrap();
    let sent = engine.take(methods::QUEUE_COMMAND, cx);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].to_string().contains(PUSH_PROMPT));
    window
        .update(cx, |shell, _, cx| {
            assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("main"));
            assert_eq!(
                crate::toast::messages(cx),
                ["Continue the session again when the agent is done."]
            );
        })
        .unwrap();
}

#[gpui::test]
fn an_older_background_service_is_not_asked(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                let older = state
                    .engine()
                    .unwrap()
                    .clone()
                    .with_test_engine_info(|info| {
                        info.capabilities
                            .retain(|c| c != capabilities::CONTINUE_CHAT_V1)
                    });
                state.set_test_engine(older);
            });
        })
        .unwrap();
    open(window, serde_json::json!({}), cx);
    assert!(engine.take(methods::CONTINUE_CHAT, cx).is_empty());
    dialog(window, cx, |dialog| {
        assert_eq!(dialog.unwrap().help(), [Help::RestartEngine])
    });
}

#[gpui::test]
fn the_dialog_is_drawn_and_works_with_the_keyboard(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    picking(window, &mut engine, cx);
    let mut cx = drawn(window, cx);
    assert!(cx.debug_bounds("continue-chat-dialog").is_some());
    let row = cx.debug_bounds("continue-chat-to-studio").unwrap();
    assert!(cx.debug_bounds("continue-chat-outside").is_none());
    cx.simulate_click(row.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    // A computer that is only paired: who reads it there.
    assert!(cx.debug_bounds("continue-chat-outside").is_some());
    cx.simulate_keystrokes("enter");
    assert_eq!(engine.take(methods::CONTINUE_CHAT, &mut cx).len(), 1);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    window
        .update(&mut cx, |shell, _, _| {
            assert!(shell.continue_chat.is_none())
        })
        .unwrap();
}

/// The session's computer can't be asked: the design's sentence, with its
/// name in it, as when `ContinueChat` finds out.
#[gpui::test]
fn a_source_that_cant_be_asked_is_named(cx: &mut gpui::TestAppContext) {
    use ContinuationRefusal as R;
    for (error, refusal) in [
        (
            "transport: Studio is offline (Direct Link)",
            R::source_offline("studio"),
        ),
        ("connection closed", R::source_offline("studio")),
        (
            "unknown method: PrepareChatContinuation",
            R::source_too_old("studio"),
        ),
        (
            "forbidden: PrepareChatContinuation needs the workspace scope",
            R::not_allowed_on_source("studio"),
        ),
    ] {
        let (window, _dir, mut engine) = shell(cx);
        open(window, serde_json::json!({ "deviceId": "studio" }), cx);
        let settle = engine.take(methods::CONTINUE_CHAT, cx);
        engine.reply(&settle[0], refused(RefusalCode::SameComputer));
        let look = engine.take(methods::PREPARE_CHAT_CONTINUATION, cx);
        engine.fail(&look[0], error);
        cx.run_until_parked();
        dialog(window, cx, |dialog| {
            let dialog = dialog.unwrap();
            assert_eq!(dialog.phase, Phase::Refused(refusal));
            assert_eq!(dialog.help(), [Help::TryAgain]);
        });
    }
}

/// Anything else that fails says so, and can be tried again.
#[gpui::test]
fn a_call_that_fails_is_told_with_a_way_on(cx: &mut gpui::TestAppContext) {
    let failed = |dialog: Option<&ContinueDialog>| {
        let dialog = dialog.unwrap();
        assert_eq!(dialog.help(), [Help::TryAgain]);
        assert!(!dialog.busy());
        match &dialog.phase {
            Phase::Failed(message) => message.to_string(),
            phase => panic!("{phase:?}"),
        }
    };
    // This computer's own session: an error of its background service isn't
    // about another computer.
    let (window, _dir, mut engine) = shell(cx);
    open(window, serde_json::json!({}), cx);
    let settle = engine.take(methods::CONTINUE_CHAT, cx);
    engine.reply(&settle[0], refused(RefusalCode::SameComputer));
    let look = engine.take(methods::PREPARE_CHAT_CONTINUATION, cx);
    engine.fail(&look[0], "the disk is full");
    cx.run_until_parked();
    let message = dialog(window, cx, failed);
    assert!(
        message.starts_with("Couldn’t continue the session"),
        "{message}"
    );
    window
        .update(cx, |shell, _, cx| {
            shell.help_continue_chat(Help::TryAgain, cx)
        })
        .unwrap();
    // Its first question fails too.
    let settle = engine.take(methods::CONTINUE_CHAT, cx);
    engine.fail(&settle[0], "connection closed");
    cx.run_until_parked();
    dialog(window, cx, failed);

    // And the continuation itself, whose computer stays picked.
    let (window, _dir, mut engine) = shell(cx);
    let asked = submitted(window, &mut engine, cx);
    engine.fail(&asked, "connection closed");
    cx.run_until_parked();
    dialog(window, cx, failed);
    window
        .update(cx, |shell, _, cx| {
            shell.help_continue_chat(Help::TryAgain, cx)
        })
        .unwrap();
    let again = engine.take(methods::CONTINUE_CHAT, cx);
    assert_eq!(again[0]["params"]["toDeviceId"], "studio");
}

#[gpui::test]
fn signing_in_there_opens_the_sign_in(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    // The settings page reads it.
    cx.update(|cx| {
        crate::history::init(
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            cx,
        )
    });
    let asked = submitted(window, &mut engine, cx);
    engine.reply(&asked, refused(RefusalCode::AgentSignedOut));
    let hosts = engine.take(methods::LIST_REMOTE_HOSTS, cx);
    engine.reply(
        &hosts[0],
        serde_json::json!({ "hosts": [
            { "id": "studio", "name": "Studio", "fingerprint": "ab", "state": "connected", "scopes": ["admin"] },
        ] }),
    );
    cx.run_until_parked();
    window
        .update(cx, |shell, _, cx| {
            shell.help_continue_chat(Help::SignIn, cx);
            assert!(shell.continue_chat.is_none());
        })
        .unwrap();
    // Settings → Providers, on that computer.
    window
        .update(cx, |shell, _, _| assert!(shell.harnesses_page.is_some()))
        .unwrap();
    let listed = engine.take(methods::LIST_HARNESSES, cx);
    assert!(
        listed
            .iter()
            .any(|request| request["params"]["targetDeviceId"] == "studio"),
        "{listed:?}"
    );
}

/// `Continue anyway` with a computer picked goes on there at once.
#[gpui::test]
fn continue_anyway_keeps_the_picked_computer(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    let asked = submitted(window, &mut engine, cx);
    engine.reply(&asked, refused(RefusalCode::Unfinished));
    cx.run_until_parked();
    let help = dialog(window, cx, |dialog| dialog.unwrap().help());
    assert_eq!(help, [Help::ContinueAnyway, Help::TryAgain]);
    window
        .update(cx, |shell, _, cx| shell.help_continue_chat(help[0], cx))
        .unwrap();
    let again = engine.take(methods::CONTINUE_CHAT, cx);
    assert_eq!(again[0]["params"]["toDeviceId"], "studio");
    assert_eq!(again[0]["params"]["startOver"], true);
}

/// Closed and opened again while the first one still runs.
#[gpui::test]
fn opening_it_again_meanwhile_says_it_is_running(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    let first = submitted(window, &mut engine, cx);
    window
        .update(cx, |shell, _, cx| {
            shell.close_continue_chat(cx);
            shell.open_continue_chat("main", cx);
        })
        .unwrap();
    let second = engine.take(methods::CONTINUE_CHAT, cx);
    engine.reply(&second[0], refused(RefusalCode::AlreadyContinuing));
    cx.run_until_parked();
    dialog(window, cx, |dialog| {
        let dialog = dialog.unwrap();
        assert_eq!(
            dialog.phase,
            Phase::Refused(refusal(RefusalCode::AlreadyContinuing, None))
        );
        assert_eq!(dialog.help(), [Help::TryAgain]);
    });
    // The first one ends: told, and this dialog stays as it is.
    engine.reply(&first, done(true));
    cx.run_until_parked();
    dialog(window, cx, |dialog| assert!(dialog.is_some()));
    cx.update(|cx| {
        assert_eq!(
            crate::toast::messages(cx),
            ["“Fix login” continues on studio"]
        )
    });
}

/// The original's computer refused the link: trying again can't make it.
#[gpui::test]
fn a_link_that_cant_be_made_offers_no_second_try(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    let asked = submitted(window, &mut engine, cx);
    let mut answer = done(false);
    answer["linkAgain"] = false.into();
    engine.reply(&asked, answer);
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(crate::toast::messages(cx), [not_linked("studio")]);
        assert!(crate::toast::last_action(cx).is_none());
    });
}

/// The turn was over, and only work it left behind ran: the status says
/// idle all along, and the agent takes a moment to end.
#[gpui::test]
fn stop_looks_again_while_the_agent_ends(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    open(window, serde_json::json!({}), cx);
    let answer = |engine: &mut FakeEngine, cx: &mut gpui::TestAppContext, answer| {
        let settle = engine.take(methods::CONTINUE_CHAT, cx);
        assert_eq!(settle.len(), 1);
        engine.reply(&settle[0], refused(RefusalCode::SameComputer));
        let look = engine.take(methods::PREPARE_CHAT_CONTINUATION, cx);
        engine.reply(&look[0], answer);
        cx.run_until_parked();
    };
    let phase =
        |cx: &mut gpui::TestAppContext| dialog(window, cx, |dialog| dialog.unwrap().phase.clone());
    let working = Phase::Refused(refusal(RefusalCode::Working, None));
    let stop = |engine: &mut FakeEngine, cx: &mut gpui::TestAppContext| {
        window
            .update(cx, |shell, _, cx| shell.help_continue_chat(Help::Stop, cx))
            .unwrap();
        let stop = engine.take(methods::QUEUE_COMMAND, cx);
        engine.reply(&stop[0], serde_json::json!({}));
    };
    answer(&mut engine, cx, refused(RefusalCode::Working));
    assert_eq!(phase(cx), working);
    stop(&mut engine, cx);
    for _ in 0..2 {
        answer(&mut engine, cx, refused(RefusalCode::Working));
        assert_eq!(phase(cx), Phase::Stopping, "not the same refusal again");
        assert!(engine.take(methods::CONTINUE_CHAT, cx).is_empty());
        cx.executor().advance_clock(STOP_RECHECK_AFTER);
    }
    answer(&mut engine, cx, serde_json::json!({ "plan": plan() }));
    assert_eq!(phase(cx), Phase::Picking);

    // One that never ends is said to be working after all.
    window
        .update(cx, |shell, _, cx| shell.check_continue_chat(false, cx))
        .unwrap();
    answer(&mut engine, cx, refused(RefusalCode::Working));
    assert_eq!(phase(cx), working);
    stop(&mut engine, cx);
    for _ in 0..STOP_RECHECKS {
        answer(&mut engine, cx, refused(RefusalCode::Working));
        cx.executor().advance_clock(STOP_RECHECK_AFTER);
    }
    assert_eq!(phase(cx), working);
    assert!(engine.take(methods::CONTINUE_CHAT, cx).is_empty());
}

/// A look after a stop that ends any other way ends the looking too: the
/// next one says what it does, and offers Stop again at once.
#[gpui::test]
fn a_look_that_fails_after_a_stop_is_the_last(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    open(window, serde_json::json!({}), cx);
    for settle_refuses in [false, true] {
        window
            .update(cx, |shell, _, cx| {
                let dialog = shell.continue_chat.as_mut().unwrap();
                dialog.rechecks = STOP_RECHECKS;
                shell.check_continue_chat(false, cx);
            })
            .unwrap();
        // The latest: a check that was replaced is asked for as well.
        let settle = engine.take(methods::CONTINUE_CHAT, cx).pop().unwrap();
        if settle_refuses {
            engine.reply(&settle, refused(RefusalCode::Unfinished));
        } else {
            engine.reply(&settle, refused(RefusalCode::SameComputer));
            let look = engine.take(methods::PREPARE_CHAT_CONTINUATION, cx);
            // Nothing the dialog can read, as any call that fails.
            engine.reply(&look[0], serde_json::json!("no"));
        }
        cx.run_until_parked();
        dialog(window, cx, |dialog| {
            let dialog = dialog.unwrap();
            assert!(!dialog.busy(), "{:?}", dialog.phase);
            assert_eq!(dialog.rechecks, 0);
        });
    }
}

/// The two ways in, as the person takes them.
#[gpui::test]
fn the_menu_row_and_the_palette_open_it(cx: &mut gpui::TestAppContext) {
    let (window, _dir, _engine) = shell(cx);
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, cx| {
                state.chats = vec![chat(serde_json::json!({}))];
                state.select_chat(Some("main".into()), cx);
            });
        })
        .unwrap();
    let mut cx = drawn(window, cx);
    window
        .update(&mut cx, |shell, _, cx| {
            shell.fixture_continue_chat_menu("main", cx)
        })
        .unwrap();
    cx.run_until_parked();
    let row = cx.debug_bounds("chat-menu-continue").unwrap();
    cx.simulate_click(row.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    let opened = |cx: &mut gpui::VisualTestContext| {
        window
            .update(cx, |shell, _, cx| {
                let opened = shell.continue_chat.take().map(|dialog| dialog.chat_id);
                cx.notify();
                opened
            })
            .unwrap()
    };
    assert_eq!(opened(&mut cx).as_deref(), Some("main"));

    window
        .update(&mut cx, |shell, window, cx| {
            shell.toggle_command_palette(window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    cx.simulate_input("another computer");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(opened(&mut cx).as_deref(), Some("main"));
}

/// The smallest window, ten computers and everything there is to say: the
/// buttons stay in it, and so does the computer the arrows pick.
#[gpui::test]
fn a_low_window_keeps_the_buttons_and_the_picked_row(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    let mut cx = drawn(window, cx);
    cx.simulate_resize(gpui::size(px(640.0), px(480.0)));
    // Opened in a window that shows, it has the keyboard.
    picking(window, &mut engine, &mut cx);
    window
        .update(&mut cx, |shell, _, cx| {
            shell.state.update(cx, |state, cx| {
                for ix in 0..10 {
                    let mut other = device(&format!("pc-{ix}"), "linux", &[]);
                    other.last_seen_at = Some(Utc::now());
                    state.devices.push(other);
                }
                cx.notify();
            });
            let plan = shell.continue_chat.as_mut().unwrap().plan.as_mut().unwrap();
            plan.pull_request = Some(42);
            plan.submodules = true;
            plan.hidden_edits = 2;
        })
        .unwrap();
    cx.run_until_parked();
    for step in 0..12 {
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        let picked = window
            .update(&mut cx, |shell, _, _| {
                let picked = shell.continue_chat.as_ref().unwrap().picked.as_ref();
                picked.unwrap().id.clone()
            })
            .unwrap();
        let selector: &'static str = format!("continue-chat-to-{picked}").leak();
        let row = cx.debug_bounds(selector).unwrap();
        let body = cx.debug_bounds("continue-chat-body").unwrap();
        assert!(
            row.top() >= body.top() && row.bottom() <= body.bottom(),
            "{step}: {picked} is at {row:?}, outside {body:?}"
        );
        let button = cx.debug_bounds("continue-chat-submit").unwrap();
        assert!(button.bottom() <= px(480.0), "{button:?}");
        assert!(button.top() >= body.bottom());
    }

    // Why it was refused shows without scrolling, also the second time.
    for again in [false, true] {
        window
            .update(&mut cx, |shell, _, cx| match again {
                false => shell.submit_continue_chat(false, cx),
                true => {
                    let dialog = shell.continue_chat.as_ref().unwrap();
                    dialog.body_scroll.set_offset(gpui::Point::default());
                    shell.help_continue_chat(Help::TryAgain, cx)
                }
            })
            .unwrap();
        let asked = engine.take(methods::CONTINUE_CHAT, &mut cx);
        engine.reply(&asked[0], refused(RefusalCode::CloneFailed));
        cx.run_until_parked();
        let why = cx.debug_bounds("continue-chat-refusal").unwrap();
        let body = cx.debug_bounds("continue-chat-body").unwrap();
        assert!(
            why.top() >= body.top() && why.bottom() <= body.bottom(),
            "{why:?} is outside {body:?}"
        );
    }
}

#[gpui::test]
fn without_another_computer_there_is_only_that_to_say(cx: &mut gpui::TestAppContext) {
    let (window, _dir, mut engine) = shell(cx);
    picking(window, &mut engine, cx);
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, cx| {
                state.devices.retain(|device| device.id == "here");
                cx.notify();
            });
        })
        .unwrap();
    let mut cx = drawn(window, cx);
    assert!(cx.debug_bounds("continue-chat-no-computer").is_some());
    assert!(cx.debug_bounds("continue-chat-submit").is_none());
    let close = cx.debug_bounds("continue-chat-cancel").unwrap();
    cx.simulate_click(close.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    dialog(window, &mut cx, |dialog| assert!(dialog.is_none()));
}
