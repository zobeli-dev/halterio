//! The composer's question panel, from an incoming question to the answer.
//! A two-way answer sends the fork request first (IM40).

use super::tests::composer_focus_window;
use super::*;
use chrono::Utc;
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::workspace::capabilities;
use halterio_rpc::methods;

const CHAT: &str = "chat";
const HOST: &str = "the-studio";

fn chat() -> halterio_proto::Chat {
    serde_json::from_value(serde_json::json!({
        "id": CHAT, "deviceId": HOST, "title": "Storage", "archived": false,
        "createdAt": Utc::now(), "cwd": "/repo",
        "config": { "harness": "claude-code", "sandbox": "workspace-write" },
    }))
    .unwrap()
}

fn question(options: &[&str], multi: bool) -> UserInputQuestion {
    UserInputQuestion {
        id: "q1".into(),
        header: "Storage".into(),
        question: "Which database should I use?".into(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        multi_select: multi,
        prefill: None,
        multiline: false,
        option_details: Vec::new(),
    }
}

fn entry(id: &str, role: MessageRole, parts: Vec<MessagePart>) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts,
        created_at: 0,
        device_id: HOST.into(),
        status: Some(halterio_doc::MessageStatus::Streaming),
        continuation_of: None,
        duration_ms: None,
    }
}

struct Panel {
    cx: VisualTestContext,
    window: gpui::WindowHandle<Composer>,
    state: Entity<AppState>,
    requests: tokio::sync::mpsc::Receiver<String>,
    replies: tokio::sync::mpsc::Sender<String>,
    forked: std::rc::Rc<std::cell::RefCell<Vec<(String, String, String)>>>,
    _events: gpui::Subscription,
    _dir: tempfile::TempDir,
    _guard: tokio::runtime::EnterGuard<'static>,
    _runtime: &'static tokio::runtime::Runtime,
}

impl Panel {
    /// The session `CHAT`, its turn `u1` waiting on `questions`.
    fn asked(&mut self, questions: Vec<UserInputQuestion>) {
        self.asked_as("r1", questions);
    }

    fn asked_as(&mut self, request_id: &str, questions: Vec<UserInputQuestion>) {
        let request_id = request_id.to_owned();
        let window = self.window;
        self.state.update(&mut self.cx, |state, cx| {
            state.chats = vec![chat()];
            state.selected_chat = Some(CHAT.into());
            if state.devices.is_empty() {
                state.devices = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": HOST, "name": "Studio", "platform": "macos",
                        "capabilities": [capabilities::QUESTION_FORK_V1],
                    }))
                    .unwrap(),
                ];
            }
            state.transcript = vec![
                entry(
                    "u1",
                    MessageRole::User,
                    vec![MessagePart::Text {
                        id: "t".into(),
                        text: "Set up storage".into(),
                    }],
                ),
                entry(
                    "a1",
                    MessageRole::Assistant,
                    vec![MessagePart::Input {
                        id: format!("in-{request_id}"),
                        request_id,
                        questions,
                        resolved: false,
                    }],
                ),
            ];
            cx.notify();
        });
        window.update(&mut self.cx, |_, _, cx| cx.notify()).unwrap();
        self.cx.run_until_parked();
    }

    fn with_composer<R>(
        &mut self,
        f: impl FnOnce(&mut Composer, &mut Context<Composer>) -> R,
    ) -> R {
        let out = self
            .window
            .update(&mut self.cx, |composer, _, cx| f(composer, cx))
            .unwrap();
        self.cx.run_until_parked();
        out
    }

    /// The question panel shows.
    fn panel_up(&mut self) -> bool {
        self.with_composer(|composer, _| composer.wizard.is_some())
    }

    fn shown(&mut self, selector: &'static str) -> bool {
        self.cx.debug_bounds(selector).is_some()
    }

    fn click(&mut self, selector: &'static str) {
        let target = self
            .cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is on screen"));
        self.cx.simulate_click(target.center(), Default::default());
        self.cx.run_until_parked();
    }

    fn wait_for_pick(&mut self) {
        self.cx
            .executor()
            .advance_clock(Duration::from_millis(AUTO_ADVANCE_MS * 2));
        self.cx.run_until_parked();
    }

    fn page(&mut self) -> usize {
        self.with_composer(|composer, _| composer.wizard.as_ref().unwrap().page)
    }

    /// The forks and session commands sent so far (the model picker's own
    /// list reads left out).
    fn sent(&mut self) -> Vec<serde_json::Value> {
        std::iter::from_fn(|| self.requests.try_recv().ok())
            .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
            .filter(|request| {
                request["method"] == methods::FORK_CHAT_AT
                    || request["method"] == methods::QUEUE_COMMAND
            })
            .collect()
    }

    /// Answer the arm's `GetCheckoutDiff` with `ok` or `err`; the other
    /// requests sent meanwhile are dropped.
    fn checkout_is(&mut self, ok: Option<serde_json::Value>, err: Option<&str>) {
        let request = std::iter::from_fn(|| self.requests.try_recv().ok())
            .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
            .find(|request| request["method"] == methods::GET_CHECKOUT_DIFF)
            .expect("arming asks for the checkout's diff");
        assert_eq!(request["params"]["cwd"], "/repo");
        assert_eq!(request["params"]["targetDeviceId"], HOST);
        let mut frame = serde_json::json!({ "id": request["id"] });
        if let Some(ok) = ok {
            frame["ok"] = ok;
        }
        if let Some(err) = err {
            frame["err"] = err.into();
        }
        self.reply(frame);
    }

    fn reply(&mut self, frame: serde_json::Value) {
        self.replies.try_send(frame.to_string()).unwrap();
        for _ in 0..20 {
            self._runtime.block_on(tokio::task::yield_now());
        }
        self.cx.run_until_parked();
    }

    /// Arm the panel, pick Postgres here and SQLite for the fork, submit.
    fn answer_both(&mut self) {
        self.click("question-fork-toggle");
        assert!(self.with_composer(|composer, _| composer.two_ways().is_some()));
        // The session's pick waits instead of sending on its own.
        self.with_composer(|composer, cx| composer.wizard_select(0, cx));
        self.cx
            .executor()
            .advance_clock(Duration::from_millis(AUTO_ADVANCE_MS * 4));
        self.cx.run_until_parked();
        assert!(self.sent().is_empty(), "nothing goes out on the first pick");
        self.click("question-fork-pick-1");
        self.with_composer(|composer, cx| composer.wizard_advance(cx));
    }
}

fn panel(cx: &mut TestAppContext) -> Panel {
    let runtime: &'static tokio::runtime::Runtime = Box::leak(Box::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    ));
    let guard = runtime.enter();
    let (out, requests) = tokio::sync::mpsc::channel(64);
    let (replies, inbound) = tokio::sync::mpsc::channel(64);
    let engine =
        crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound));
    let (dir, window) = composer_focus_window(cx);
    let state = window
        .read_with(cx, |composer, _| composer.state.clone())
        .unwrap();
    state.update(cx, |state, _| state.set_test_engine(engine));
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let composer = window.update(&mut cx, |_, _, cx| cx.entity()).unwrap();
    let forked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let events = cx.update(|_, cx| {
        let forked = forked.clone();
        cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
            if let ComposerEvent::QuestionForked {
                source_chat_id,
                chat,
                prompt,
            } = event
            {
                forked
                    .borrow_mut()
                    .push((source_chat_id.clone(), chat.id.clone(), prompt.clone()));
            }
        })
    });
    Panel {
        cx,
        window,
        state,
        requests,
        replies,
        forked,
        _events: events,
        _dir: dir,
        _guard: guard,
        _runtime: runtime,
    }
}

#[gpui::test]
fn typing_during_auto_advance_keeps_the_answer_for_submit(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    panel.asked(vec![question(&["Postgres", "SQLite"], false)]);
    panel.click("wizard-option-0");
    panel
        .window
        .update(&mut panel.cx, |composer, window, cx| {
            let focus = composer.input.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
        })
        .unwrap();
    panel.cx.simulate_input("  Ask the team  ");
    panel.wait_for_pick();
    assert!(panel.sent().is_empty(), "typing cancels the pending answer");
    assert!(panel.shown("wizard-override"));
    panel.click("wizard-submit");
    let sent = panel.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["params"]["command"]["answers"][0]["labels"],
        serde_json::json!(["Ask the team"])
    );
}

#[gpui::test]
fn picking_with_text_never_sends_it_and_clearing_restores_the_choice(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    let mut q = question(&["Postgres", "SQLite"], false);
    q.prefill = Some("Let me check".into());
    panel.asked(vec![q]);
    panel.click("wizard-option-0");
    panel.click("wizard-option-1");
    panel.wait_for_pick();
    assert!(
        panel.sent().is_empty(),
        "a pick cannot send a written answer"
    );
    assert!(panel.shown("wizard-override"));
    panel.with_composer(|composer, cx| {
        composer
            .input
            .update(cx, |input, cx| input.set_text("", cx));
    });
    panel.wait_for_pick();
    assert!(panel.sent().is_empty());
    assert!(!panel.shown("wizard-override"));
    panel.click("wizard-submit");
    let sent = panel.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["params"]["command"]["answers"][0]["labels"],
        serde_json::json!(["SQLite"])
    );
}

#[gpui::test]
fn rejected_answer_restores_edits_and_keeps_the_new_draft(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    panel.asked(vec![question(&["Postgres", "SQLite"], true)]);
    panel.click("wizard-option-1");
    panel.with_composer(|composer, cx| composer.prefill("  Ask the team  ".into(), cx));
    panel.click("wizard-submit");
    let request = panel.sent().remove(0);
    assert!(!panel.panel_up());
    panel.with_composer(|composer, cx| composer.prefill("ordinary draft".into(), cx));
    panel.reply(serde_json::json!({ "id": request["id"], "err": "connection dropped" }));
    assert!(panel.shown("wizard-override"));
    panel.with_composer(|composer, cx| {
        assert_eq!(composer.input.read(cx).text(), "  Ask the team  ");
        assert!(composer.wizard.as_ref().unwrap().is_picked(1));
    });
    panel.click("wizard-submit");
    let retry = panel.sent().remove(0);
    assert_eq!(request["params"], retry["params"]);
    panel
        .with_composer(|composer, cx| assert_eq!(composer.input.read(cx).text(), "ordinary draft"));
    panel.asked_as("replacement", vec![question(&["Old", "New"], true)]);
    panel.click("wizard-option-0");
    panel.reply(serde_json::json!({ "id": retry["id"], "err": "connection dropped" }));
    panel.with_composer(|composer, cx| {
        let wizard = composer.wizard.as_ref().unwrap();
        assert_eq!(wizard.request_id, "replacement");
        assert!(wizard.is_picked(0));
        assert!(composer.input.read(cx).is_empty());
    });
}

#[gpui::test]
fn next_does_not_send_the_following_pages_prefill(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    let mut next = question(&[], false);
    next.id = "note".into();
    next.prefill = Some("Review before sending".into());
    panel.asked(vec![question(&["Postgres", "SQLite"], false), next]);
    panel.click("wizard-option-0");
    panel.click("wizard-submit");
    assert_eq!(panel.page(), 1);
    panel.wait_for_pick();
    assert!(panel.sent().is_empty(), "Next advanced only one page");
    assert_eq!(panel.page(), 1);
}

#[gpui::test]
fn back_cancels_the_choice_timer(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    let mut next = question(&["Yes", "No"], false);
    next.id = "confirm".into();
    panel.asked(vec![question(&["Postgres", "SQLite"], true), next]);
    panel.click("wizard-option-0");
    panel.click("wizard-submit");
    panel.click("wizard-option-1");
    panel.with_composer(|composer, cx| composer.wizard_back(cx));
    panel.wait_for_pick();
    assert_eq!(panel.page(), 0, "Back must stay on the previous question");
    assert!(panel.sent().is_empty());
}

#[gpui::test]
fn only_the_latest_unedited_choice_advances(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    let q = question(&["Postgres", "SQLite"], false);
    panel.asked(vec![q.clone()]);
    panel.click("wizard-option-0");
    panel.with_composer(|composer, cx| {
        composer.prefill("typing".into(), cx);
        composer.prefill(String::new(), cx);
    });
    panel.wait_for_pick();
    assert!(panel.sent().is_empty(), "clearing is still an edit");
    panel.click("wizard-option-0");
    panel.asked_as("replacement", vec![q.clone()]);
    panel.wait_for_pick();
    assert!(panel.sent().is_empty());
    panel.click("wizard-option-0");
    let half = Duration::from_millis(AUTO_ADVANCE_MS / 2 + 1);
    panel.cx.executor().advance_clock(half);
    panel.click("wizard-option-1");
    panel.cx.executor().advance_clock(half);
    panel.cx.run_until_parked();
    assert!(panel.sent().is_empty(), "the first pick lost its timer");
    panel.asked_as("replacement", vec![q]); // A state refresh is not an edit.
    panel.wait_for_pick();
    let sent = panel.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["command"]["requestId"], "replacement");
    assert_eq!(
        sent[0]["params"]["command"]["answers"][0]["labels"],
        serde_json::json!(["SQLite"])
    );
}

#[gpui::test]
fn a_plan_can_be_read_before_submitting_a_choice(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    panel.cx.simulate_resize(size(px(640.0), px(480.0)));
    panel.cx.update(|window, _| window.set_rem_size(px(20.0)));
    let mut plan = question(&["Postgres", "SQLite"], false);
    plan.option_details = plan
        .options
        .iter()
        .map(|name| halterio_proto::UserInputOptionDetail {
            description: Some(format!("Plan for {name}")),
            preview: Some(format!("Set up {name}\n").repeat(32)),
        })
        .collect();
    panel.asked(vec![plan]);
    assert!(panel.shown("wizard-preview-0"));
    panel.click("wizard-submit");
    panel
        .window
        .update(&mut panel.cx, |composer, window, cx| {
            window.focus(&composer.wizard_focus, cx);
        })
        .unwrap();
    panel.cx.simulate_keystrokes("enter");
    assert!(
        panel.sent().is_empty(),
        "a dimmed button and Enter cannot send an empty answer"
    );
    assert!(panel.panel_up());

    panel.click("wizard-option-1");
    assert!(panel.shown("wizard-preview-1"));
    assert!(!panel.shown("wizard-preview-0"));
    panel
        .cx
        .executor()
        .advance_clock(Duration::from_millis(AUTO_ADVANCE_MS * 4));
    panel.cx.run_until_parked();
    assert!(
        panel.sent().is_empty(),
        "the plan waits for an explicit submit"
    );
    // Opening the sidebar can leave just this much room for the composer.
    panel.cx.simulate_resize(size(px(330.0), px(420.0)));
    panel.cx.run_until_parked();
    let scroll = panel.with_composer(|composer, _| composer.wizard_scroll.body.clone());
    let submit = panel.cx.debug_bounds("wizard-submit").unwrap();
    assert!(scroll.bounds().size.height > px(0.0));
    assert!(scroll.bounds().bottom() < submit.top());
    assert!(submit.right() <= px(330.0) && submit.bottom() <= px(420.0));
    panel
        .window
        .update(&mut panel.cx, |composer, window, cx| {
            window.focus(&composer.wizard_focus, cx);
        })
        .unwrap();
    panel.cx.simulate_keystrokes("pagedown");
    assert!(scroll.offset().y < px(0.0));
    panel.cx.simulate_event(ScrollWheelEvent {
        position: scroll.bounds().center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-2000.0))),
        ..Default::default()
    });
    assert!(
        panel.cx.debug_bounds("wizard-preview-1").unwrap().bottom() <= scroll.bounds().bottom()
    );
    assert_eq!(panel.cx.debug_bounds("wizard-submit").unwrap(), submit);
    panel.click("wizard-submit");
    let sent = panel.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["method"], methods::QUEUE_COMMAND);
    assert_eq!(
        sent[0]["params"]["command"]["answers"][0]["labels"],
        serde_json::json!(["SQLite"])
    );
    assert!(!panel.panel_up());
}

#[gpui::test]
fn answering_two_ways_forks_first_then_answers_the_session(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    panel.asked(vec![question(&["Postgres", "SQLite"], false)]);
    assert!(panel.panel_up());
    panel.answer_both();

    // One request: the fork, at the turn's user message, in a new worktree.
    let sent = panel.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    let fork = &sent[0];
    assert_eq!(fork["method"], methods::FORK_CHAT_AT);
    assert_eq!(fork["params"]["sourceChatId"], CHAT);
    assert_eq!(fork["params"]["messageId"], "u1");
    assert_eq!(fork["params"]["parentChatId"], CHAT);
    assert_eq!(fork["params"]["worktree"], true);
    assert_eq!(fork["params"]["targetDeviceId"], HOST);
    let fork_id = fork["params"]["chatId"].as_str().unwrap().to_owned();
    assert!(panel.panel_up(), "the panel waits for the fork");
    assert!(panel.forked.borrow().is_empty());

    let mut made = serde_json::to_value(chat()).unwrap();
    made["id"] = fork_id.clone().into();
    made["parentChatId"] = CHAT.into();
    panel.reply(serde_json::json!({ "id": fork["id"], "ok": made }));

    // Then one answer, the session's own.
    let sent = panel.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    let answer = &sent[0];
    assert_eq!(answer["method"], methods::QUEUE_COMMAND);
    assert_eq!(answer["params"]["chatId"], CHAT);
    assert_eq!(answer["params"]["command"]["kind"], "respondInput");
    assert_eq!(answer["params"]["command"]["requestId"], "r1");
    assert_eq!(
        answer["params"]["command"]["answers"][0]["labels"],
        serde_json::json!(["Postgres"])
    );
    assert!(!panel.panel_up(), "answered, the panel goes");

    // The shell gets the fork and its first message: the second answer.
    let forked = panel.forked.borrow().clone();
    assert_eq!(forked.len(), 1);
    let (source, chat_id, prompt) = &forked[0];
    assert_eq!(
        (source.as_str(), chat_id.as_str()),
        (CHAT, fork_id.as_str())
    );
    assert!(prompt.contains("Which database should I use?"), "{prompt}");
    assert!(prompt.contains("My answer here: SQLite"), "{prompt}");
    assert!(!prompt.contains("Postgres"), "{prompt}");
}

#[gpui::test]
fn a_fork_that_fails_leaves_the_question_unanswered(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    panel.asked(vec![question(&["Postgres", "SQLite"], false)]);
    panel.answer_both();
    let sent = panel.sent();
    assert_eq!(sent.len(), 1);
    panel.reply(serde_json::json!({ "id": sent[0]["id"], "err": "This chat's folder isn't a git checkout with a commit" }));
    assert!(panel.sent().is_empty(), "no answer without its fork");
    assert!(panel.panel_up());
    let two = panel
        .with_composer(|composer, _| composer.two_ways().cloned())
        .unwrap();
    assert!(!two.forking);
    assert!(
        two.error
            .as_deref()
            .unwrap_or_default()
            .starts_with("Couldn’t start the fork"),
        "{two:?}"
    );
    assert!(panel.forked.borrow().is_empty());
}

fn diff(additions: u32) -> serde_json::Value {
    serde_json::json!({
        "checkoutId": "c1", "deviceId": HOST, "cwd": "/repo", "patch": "",
        "files": [], "additions": additions, "deletions": 0, "truncated": false,
        "checksum": "", "updatedAt": Utc::now(),
    })
}

#[gpui::test]
fn the_checkout_choice_shows_only_with_uncommitted_changes(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    panel.asked(vec![question(&["Postgres", "SQLite"], false)]);
    panel.click("question-fork-toggle");
    // Until the host answers, the choice is offered.
    assert!(panel.shown("question-fork-checkout"));
    panel.checkout_is(Some(diff(0)), None);
    assert!(!panel.shown("question-fork-checkout"), "clean: nothing stays behind");
    // Armed again, on a checkout with uncommitted changes.
    panel.click("question-fork-toggle");
    panel.click("question-fork-toggle");
    panel.checkout_is(Some(diff(3)), None);
    assert!(panel.shown("question-fork-checkout"));
    panel.click("question-fork-checkout");
    assert!(panel.with_composer(|composer, _| composer.two_ways().unwrap().same_checkout));
    panel.with_composer(|composer, cx| composer.wizard_select(0, cx));
    panel.click("question-fork-pick-1");
    panel.with_composer(|composer, cx| composer.wizard_advance(cx));
    let sent = panel.sent();
    assert_eq!(sent[0]["params"]["worktree"], false);
}

#[gpui::test]
fn several_questions_or_a_multiple_choice_answer_one_way(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    for (request, questions) in [
        ("multi", vec![question(&["Postgres", "SQLite"], true)]),
        ("one-option", vec![question(&["Postgres"], false)]),
        (
            "two-questions",
            vec![
                question(&["Postgres", "SQLite"], false),
                question(&["Yes", "No"], false),
            ],
        ),
    ] {
        panel.asked_as(request, questions);
        assert!(panel.panel_up(), "{request}");
        assert!(!panel.shown("question-fork-toggle"), "{request}");
    }
    // Unarmed, a pick still sends at once.
    panel.asked_as("single", vec![question(&["Postgres", "SQLite"], false)]);
    assert!(panel.shown("question-fork-toggle"));
    panel.with_composer(|composer, cx| composer.wizard_select(1, cx));
    panel
        .cx
        .executor()
        .advance_clock(Duration::from_millis(AUTO_ADVANCE_MS * 4));
    panel.cx.run_until_parked();
    let sent = panel.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["method"], methods::QUEUE_COMMAND);
}

#[gpui::test]
fn a_folder_without_git_forks_in_place(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    panel.asked(vec![question(&["Postgres", "SQLite"], false)]);
    panel.click("question-fork-toggle");
    panel.checkout_is(None, Some("not a git checkout"));
    let two = panel
        .with_composer(|composer, _| composer.two_ways().cloned())
        .unwrap();
    assert_eq!(two.checkout, question_fork::Checkout::NotGit);
    assert!(two.same_checkout);
    panel.with_composer(|composer, cx| composer.wizard_select(0, cx));
    panel.click("question-fork-pick-1");
    panel.with_composer(|composer, cx| composer.wizard_advance(cx));
    assert_eq!(panel.sent()[0]["params"]["worktree"], false);
}

#[gpui::test]
fn a_failed_worktree_fork_offers_the_checkout(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    panel.asked(vec![question(&["Postgres", "SQLite"], false)]);
    panel.click("question-fork-toggle");
    panel.checkout_is(Some(diff(0)), None);
    panel.with_composer(|composer, cx| composer.wizard_select(0, cx));
    panel.click("question-fork-pick-1");
    panel.with_composer(|composer, cx| composer.wizard_advance(cx));
    let sent = panel.sent();
    panel.reply(serde_json::json!({ "id": sent[0]["id"], "err": "worktree failed" }));
    assert!(panel.shown("question-fork-checkout"));
}

#[gpui::test]
fn an_older_host_is_not_offered_two_ways(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    panel.state.update(&mut panel.cx, |state, _| {
        state.devices = vec![
            serde_json::from_value(serde_json::json!({
                "id": HOST, "name": "Studio", "platform": "macos", "capabilities": [],
            }))
            .unwrap(),
        ];
    });
    panel.asked(vec![question(&["Postgres", "SQLite"], false)]);
    assert!(panel.panel_up());
    assert!(!panel.shown("question-fork-toggle"));
}

#[gpui::test]
fn the_session_answer_is_fixed_while_forking(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    panel.asked(vec![question(&["Postgres", "SQLite", "Files"], false)]);
    panel.answer_both();
    let sent = panel.sent();
    assert_eq!(sent[0]["method"], methods::FORK_CHAT_AT);
    // A click on another option while the fork is being made changes nothing.
    panel.with_composer(|composer, cx| composer.wizard_select(2, cx));
    assert!(panel.with_composer(|composer, _| composer.wizard.as_ref().unwrap().is_picked(0)));
    let mut made = serde_json::to_value(chat()).unwrap();
    made["id"] = sent[0]["params"]["chatId"].clone();
    panel.reply(serde_json::json!({ "id": sent[0]["id"], "ok": made }));
    let answer = panel.sent();
    assert_eq!(
        answer[0]["params"]["command"]["answers"][0]["labels"],
        serde_json::json!(["Postgres"])
    );
}

#[gpui::test]
fn a_typed_answer_enables_answer_both(cx: &mut TestAppContext) {
    let mut panel = panel(cx);
    panel.asked(vec![question(&["Postgres", "SQLite"], false)]);
    panel.click("question-fork-toggle");
    panel.click("question-fork-pick-1");
    let can = |panel: &mut Panel, typed: &'static str| {
        panel.with_composer(move |composer, _| composer.two_ways_submit("Submit", false, typed).1)
    };
    assert!(!can(&mut panel, ""));
    assert!(!can(&mut panel, "SQLite"), "the fork's own answer");
    assert!(can(&mut panel, "DuckDB"));
    panel.click("wizard-option-0");
    assert!(
        !can(&mut panel, "SQLite"),
        "text overrides the session pick"
    );
    assert!(can(&mut panel, ""), "clearing restores the session pick");
}
