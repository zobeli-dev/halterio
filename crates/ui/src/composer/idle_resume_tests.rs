//! IM1 in the composer: when a send stops to ask, and what each answer
//! sends to the chat's host.

use super::idle_resume::Phase;
use super::tests::composer_focus_window;
use super::*;
use chrono::Utc;
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::ContextUsage;
use halterio_proto::workspace::capabilities;
use halterio_rpc::methods;

const CHAT: &str = "chat";
const HOST: &str = "the-studio";
const DRAFT: &str = "Now add the tests";
const HOUR_MS: i64 = 60 * 60 * 1000;

fn chat(harness: &str) -> halterio_proto::Chat {
    serde_json::from_value(serde_json::json!({
        "id": CHAT, "deviceId": HOST, "title": "Big session", "archived": false,
        "createdAt": Utc::now(), "cwd": "/repo",
        "config": { "harness": harness, "sandbox": "workspace-write" },
    }))
    .unwrap()
}

fn entry(id: &str, role: MessageRole, at: i64) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: "t".into(),
            text: id.into(),
        }],
        created_at: at,
        device_id: HOST.into(),
        status: Some(halterio_doc::MessageStatus::Complete),
        continuation_of: None,
        duration_ms: (role == MessageRole::Assistant).then_some(1_000),
    }
}

struct Card {
    cx: VisualTestContext,
    window: gpui::WindowHandle<Composer>,
    state: Entity<AppState>,
    requests: tokio::sync::mpsc::Receiver<String>,
    replies: tokio::sync::mpsc::Sender<String>,
    _dir: tempfile::TempDir,
    _guard: tokio::runtime::EnterGuard<'static>,
    _runtime: &'static tokio::runtime::Runtime,
}

impl Card {
    fn change(&mut self, change: impl FnOnce(&mut AppState)) {
        let window = self.window;
        self.state.update(&mut self.cx, |state, cx| {
            change(state);
            cx.notify();
        });
        window.update(&mut self.cx, |_, _, cx| cx.notify()).unwrap();
        self.cx.run_until_parked();
    }

    /// `harness`'s session with `tokens` of context, idle `idle_ms`.
    fn session(&mut self, harness: &str, tokens: u64, idle_ms: i64) {
        let now = Utc::now().timestamp_millis();
        let harness = harness.to_owned();
        self.change(move |state| {
            state.chats = vec![chat(&harness)];
            state.selected_chat = Some(CHAT.into());
            state.devices = vec![
                serde_json::from_value(serde_json::json!({
                    "id": HOST, "name": "Studio", "platform": "macos",
                    "capabilities": [capabilities::FORK_FROM_SUMMARY_V1],
                }))
                .unwrap(),
            ];
            state.transcript = vec![
                entry("u1", MessageRole::User, now - idle_ms - 10_000),
                entry("a1", MessageRole::Assistant, now - idle_ms - 1_000),
            ];
            state.context_usage = Some(ContextUsage {
                tokens: Some(tokens),
                window: Some(200_000),
            });
        });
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

    fn type_and_send(&mut self, text: &str) {
        let text = text.to_owned();
        self.with_composer(|composer, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text(text, cx));
            composer.submit(false, cx);
        });
    }

    fn draft(&mut self) -> String {
        self.with_composer(|composer, cx| composer.input.read(cx).text().to_string())
    }

    fn phase(&mut self) -> Phase {
        self.with_composer(|composer, _| composer.idle_resume.phase.clone())
    }

    fn click(&mut self, selector: &'static str) {
        let target = self
            .cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is on screen"));
        self.cx.simulate_click(target.center(), Default::default());
        self.cx.run_until_parked();
    }

    /// Bind the composer's keys for `behavior`, focus its input and press `keys`.
    fn press(&mut self, behavior: crate::settings::ComposerSendBehavior, keys: &str) {
        self.cx.update(|_, cx| init(cx, behavior));
        self.window
            .update(&mut self.cx, |composer, window, cx| {
                let focus = composer.input.read(cx).focus_handle.clone();
                window.focus(&focus, cx);
            })
            .unwrap();
        self.cx.run_until_parked();
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    fn sent(&mut self) -> Vec<serde_json::Value> {
        std::iter::from_fn(|| self.requests.try_recv().ok())
            .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
            .collect()
    }

    /// The `QueueCommand` runs sent so far (chat, prompt, message id), each
    /// acknowledged: a chat's next send waits for the one before it.
    fn runs(&mut self) -> Vec<(String, String, String)> {
        let runs: Vec<serde_json::Value> = self
            .sent()
            .into_iter()
            .filter(|r| r["method"] == methods::QUEUE_COMMAND)
            .collect();
        for run in &runs {
            self.reply(&run["id"], serde_json::json!({ "commandId": "queued" }));
        }
        runs.iter()
            .map(|r| {
                (
                    r["params"]["chatId"].as_str().unwrap().to_owned(),
                    r["params"]["command"]["request"]["prompt"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                    r["params"]["command"]["messageId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                )
            })
            .collect()
    }

    fn reply(&mut self, id: &serde_json::Value, ok: serde_json::Value) {
        self.replies
            .try_send(serde_json::json!({ "id": id, "ok": ok }).to_string())
            .unwrap();
        // The client's reader is a tokio task on the leaked runtime.
        for _ in 0..20 {
            self._runtime.block_on(tokio::task::yield_now());
        }
        self.cx.run_until_parked();
    }
}

fn card(cx: &mut TestAppContext) -> Card {
    // Leaked: the composer's RPC tasks outlive anything this scope could hold.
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
    let cx = VisualTestContext::from_window(window.into(), cx);
    Card {
        cx,
        window,
        state,
        requests,
        replies,
        _dir: dir,
        _guard: guard,
        _runtime: runtime,
    }
}

#[gpui::test]
fn a_large_claude_session_idle_past_its_cache_asks_and_keeps_the_draft(cx: &mut TestAppContext) {
    let mut card = card(cx);
    card.session("claude-code", 182_400, 3 * HOUR_MS);
    card.type_and_send(DRAFT);
    assert!(card.cx.debug_bounds("idle-resume-card").is_some());
    // One row: the two keyed choices, "⋯" and ×.
    for choice in [
        "idle-resume-why",
        "idle-resume-continue",
        "idle-resume-compact",
        "idle-resume-more",
        "idle-resume-cancel",
    ] {
        assert!(card.cx.debug_bounds(choice).is_some(), "{choice}");
    }
    let row = card.cx.debug_bounds("idle-resume-card").unwrap();
    assert!(row.size.height <= gpui::px(44.0), "{row:?}");
    for choice in [
        "idle-resume-continue",
        "idle-resume-compact",
        "idle-resume-more",
    ] {
        let bounds = card.cx.debug_bounds(choice).unwrap();
        assert!(
            bounds.top() >= row.top() && bounds.bottom() <= row.bottom(),
            "{choice} on the card's one row"
        );
    }
    // The rest waits in "⋯".
    for choice in ["idle-resume-summary", "idle-resume-dont-ask"] {
        assert!(card.cx.debug_bounds(choice).is_none(), "{choice}");
    }
    assert!(card.runs().is_empty(), "nothing sent while asking");
    assert_eq!(card.draft(), DRAFT);
    // ×: the draft stays, nothing goes out.
    card.click("idle-resume-cancel");
    assert!(card.cx.debug_bounds("idle-resume-card").is_none());
    assert_eq!(card.draft(), DRAFT);
    assert!(card.runs().is_empty());
    // Asked again, "⋯" holds the rest.
    card.type_and_send(DRAFT);
    card.click("idle-resume-more");
    for choice in ["idle-resume-summary", "idle-resume-dont-ask"] {
        assert!(card.cx.debug_bounds(choice).is_some(), "{choice}");
    }
    assert!(card.runs().is_empty());
}

#[gpui::test]
fn a_small_a_recent_or_a_codex_session_sends_straight_away(cx: &mut TestAppContext) {
    let mut card = card(cx);
    for (harness, tokens, idle) in [
        ("claude-code", 40_000, 3 * HOUR_MS),
        ("claude-code", 182_400, 10 * 60 * 1000),
        ("codex", 182_400, 3 * HOUR_MS),
    ] {
        // Each in a session of its own: a chat's sends go out one by one.
        card.session(harness, tokens, idle);
        let id = format!("{harness}-{tokens}-{idle}");
        card.change(|state| {
            state.chats[0].id = id.clone();
            state.selected_chat = Some(id);
        });
        card.type_and_send(DRAFT);
        assert!(
            card.cx.debug_bounds("idle-resume-card").is_none(),
            "{harness} {tokens} {idle}"
        );
        let runs = card.runs();
        assert_eq!(runs.len(), 1, "{harness} {tokens} {idle}");
        assert_eq!(runs[0].1, DRAFT);
    }
}

#[gpui::test]
fn narrow_recent_session_sends_the_draft_from_the_arrow(cx: &mut TestAppContext) {
    let mut card = card(cx);
    card.cx.simulate_resize(size(px(330.0), px(420.0)));
    card.cx.update(|window, _| window.set_rem_size(px(20.0)));
    card.session("codex", 40_000, 10 * 60 * 1000);
    let draft = "Review the new checkout form and list any blockers.";
    card.with_composer(|composer, cx| {
        composer.set_available_width(330.0, cx);
        composer.prefill(draft.into(), cx);
    });
    let send = card.cx.debug_bounds("composer-send").unwrap();
    assert!(send.right() <= px(330.0) && send.bottom() <= px(420.0));
    card.click("composer-send");
    let runs = card.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].0, CHAT);
    assert_eq!(runs[0].1, draft);
}

#[gpui::test]
fn the_setting_off_sends_unasked(cx: &mut TestAppContext) {
    let mut card = card(cx);
    card.cx.update(|_, cx| {
        crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |s| {
            s.ask_before_idle_resume = false;
        })
    });
    card.session("claude-code", 182_400, 3 * HOUR_MS);
    card.type_and_send(DRAFT);
    assert!(card.cx.debug_bounds("idle-resume-card").is_none());
    assert_eq!(card.runs().len(), 1);
}

#[gpui::test]
fn continue_sends_the_draft_and_dont_ask_again_turns_the_setting_off(cx: &mut TestAppContext) {
    let mut card = card(cx);
    card.session("claude-code", 182_400, 3 * HOUR_MS);
    assert!(
        card.cx
            .update(|_, cx| crate::settings::ask_before_idle_resume(cx))
    );
    card.type_and_send(DRAFT);
    card.click("idle-resume-more");
    card.click("idle-resume-dont-ask");
    // Ticking keeps the menu up, and the box ticked.
    assert!(card.cx.debug_bounds("idle-resume-dont-ask").is_some());
    assert!(matches!(
        card.phase(),
        Phase::Asking {
            dont_ask_again: true,
            ..
        }
    ));
    // The send chord answers with the menu still up.
    let chord = crate::settings::platform_combo("mod-enter");
    card.press(crate::settings::ComposerSendBehavior::Enter, &chord);
    let runs = card.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].0, CHAT);
    assert_eq!(runs[0].1, DRAFT);
    assert!(
        !card
            .cx
            .update(|_, cx| crate::settings::ask_before_idle_resume(cx))
    );
    // Next time, no question.
    card.type_and_send("And the docs");
    assert!(card.cx.debug_bounds("idle-resume-card").is_none());
}

#[gpui::test]
fn compact_then_send_queues_the_draft_until_the_context_shrinks(cx: &mut TestAppContext) {
    let mut card = card(cx);
    card.session("claude-code", 182_400, 3 * HOUR_MS);
    card.type_and_send(DRAFT);
    card.click("idle-resume-compact");
    let runs = card.runs();
    assert_eq!(runs.len(), 1);
    let (chat, prompt, compact_id) = runs[0].clone();
    assert_eq!((chat.as_str(), prompt.as_str()), (CHAT, "/compact"));
    // Queued: progress and the message show, the composer is empty.
    assert!(card.cx.debug_bounds("idle-resume-progress").is_some());
    assert!(card.cx.debug_bounds("idle-resume-held").is_some());
    assert_eq!(card.draft(), "");
    // A draft typed meanwhile waits for the queued one.
    card.type_and_send("And then the docs");
    assert!(card.runs().is_empty(), "nothing goes out early");
    assert_eq!(card.draft(), "And then the docs");
    // The compaction turn runs and answers; the context is measured smaller.
    let now = Utc::now().timestamp_millis();
    card.change(|state| {
        state
            .transcript
            .push(entry(&compact_id, MessageRole::User, now));
        state
            .transcript
            .push(entry("compacted", MessageRole::Assistant, now + 1));
        state.context_usage = Some(ContextUsage {
            tokens: Some(9_000),
            window: Some(200_000),
        });
    });
    let runs = card.runs();
    assert_eq!(runs.len(), 1, "the draft sends once compaction is done");
    assert_eq!((runs[0].0.as_str(), runs[0].1.as_str()), (CHAT, DRAFT));
    assert_eq!(card.phase(), Phase::Idle);
    assert!(card.cx.debug_bounds("idle-resume-progress").is_none());
    assert!(card.cx.debug_bounds("idle-resume-held").is_none());
    // The newer draft is still in the composer, and nothing else went out.
    assert_eq!(card.draft(), "And then the docs");
    card.change(|state| state.queue.clear());
    assert!(card.runs().is_empty(), "sent once");
}

#[gpui::test]
fn cancel_while_compacting_gives_the_message_back(cx: &mut TestAppContext) {
    let mut card = card(cx);
    card.session("claude-code", 182_400, 3 * HOUR_MS);
    card.with_composer(|composer, _| {
        composer.attachments.insert(
            CHAT.into(),
            vec![crate::attachments::stage_png_bytes(
                "shot.png".into(),
                vec![1, 2, 3],
            )],
        );
    });
    card.type_and_send(DRAFT);
    card.click("idle-resume-compact");
    assert_eq!(card.runs().len(), 1);
    let staged = |card: &mut Card| {
        card.with_composer(|composer, _| composer.attachments.get(CHAT).map_or(0, Vec::len))
    };
    assert_eq!((card.draft(), staged(&mut card)), (String::new(), 0));
    // Typed meanwhile: stays, after the message that comes back.
    card.with_composer(|composer, cx| {
        composer
            .input
            .update(cx, |input, cx| input.set_text("Also this".to_owned(), cx));
    });
    card.click("idle-resume-stop");
    assert_eq!(card.phase(), Phase::Idle);
    assert_eq!(card.draft(), format!("{DRAFT}\n\nAlso this"));
    assert_eq!(staged(&mut card), 1, "the image comes back too");
    assert!(card.runs().is_empty(), "nothing sent");
}

#[gpui::test]
fn a_compaction_that_leaves_the_context_as_it_was_keeps_the_draft_with_an_error(
    cx: &mut TestAppContext,
) {
    let mut card = card(cx);
    card.session("claude-code", 182_400, 3 * HOUR_MS);
    card.type_and_send(DRAFT);
    card.click("idle-resume-compact");
    let compact_id = card.runs()[0].2.clone();
    let now = Utc::now().timestamp_millis();
    card.change(|state| {
        state
            .transcript
            .push(entry(&compact_id, MessageRole::User, now));
        state
            .transcript
            .push(entry("error", MessageRole::Assistant, now + 1));
    });
    // A late measurement gets its grace: other changes meanwhile don't end it.
    card.change(|state| state.queue.clear());
    assert!(matches!(card.phase(), Phase::Compacting { .. }));
    assert!(card.with_composer(|composer, _| composer.failure.is_none()));
    // None comes.
    card.cx
        .executor()
        .advance_clock(crate::idle_resume::LATE_MEASUREMENT_GRACE * 2);
    card.cx.run_until_parked();
    assert_eq!(card.phase(), Phase::Idle);
    assert!(card.runs().is_empty(), "nothing sent");
    assert_eq!(card.draft(), DRAFT);
    let failure = card.with_composer(|composer, _| composer.failure.clone());
    assert_eq!(
        failure.as_ref().map(|f| f.as_ref()),
        Some(crate::idle_resume::COMPACT_FAILED)
    );
}

#[gpui::test]
fn a_new_session_from_a_summary_gets_the_draft(cx: &mut TestAppContext) {
    let mut card = card(cx);
    card.session("claude-code", 182_400, 3 * HOUR_MS);
    card.type_and_send(DRAFT);
    card.click("idle-resume-more");
    card.click("idle-resume-summary");
    let fork = card
        .sent()
        .into_iter()
        .find(|r| r["method"] == methods::FORK_CHAT_AT)
        .expect("asked the host for the new session");
    assert_eq!(fork["params"]["sourceChatId"], CHAT);
    assert_eq!(fork["params"]["messageId"], "u1");
    assert_eq!(fork["params"]["fromSummary"], true);
    assert_eq!(fork["params"]["targetDeviceId"], HOST);
    let new_id = fork["params"]["chatId"].as_str().unwrap().to_owned();
    assert!(card.cx.debug_bounds("idle-resume-progress").is_some());
    let mut new_chat = chat("claude-code");
    new_chat.id = new_id.clone();
    new_chat.title = Some("Big session (continued)".into());
    card.reply(&fork["id"], serde_json::to_value(&new_chat).unwrap());
    // Opened, with the draft moved over; it sends once the session is listed.
    assert_eq!(
        card.state
            .read_with(&card.cx, |s, _| s.selected_chat.clone()),
        Some(new_id.clone())
    );
    assert!(card.runs().is_empty());
    card.change(move |state| {
        state.chats.push(new_chat);
        state.transcript.clear();
        state.context_usage = None;
    });
    let runs = card.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        (runs[0].0.as_str(), runs[0].1.as_str()),
        (new_id.as_str(), DRAFT)
    );
    assert_eq!(card.phase(), Phase::Idle);
    // The old session keeps no copy of the draft.
    let old_draft = card.with_composer(|composer, _| composer.drafts.get(CHAT).cloned());
    assert_eq!(old_draft, None);
}

#[gpui::test]
fn a_host_without_summary_sessions_isnt_offered_one(cx: &mut TestAppContext) {
    let mut card = card(cx);
    card.session("claude-code", 182_400, 3 * HOUR_MS);
    card.change(|state| state.devices[0].capabilities.clear());
    card.type_and_send(DRAFT);
    assert!(card.cx.debug_bounds("idle-resume-card").is_some());
    card.click("idle-resume-more");
    assert!(card.cx.debug_bounds("idle-resume-dont-ask").is_some());
    assert!(card.cx.debug_bounds("idle-resume-summary").is_none());
}

#[gpui::test]
fn a_typed_command_goes_through_unasked(cx: &mut TestAppContext) {
    let mut card = card(cx);
    card.session("claude-code", 182_400, 3 * HOUR_MS);
    card.type_and_send("/compact");
    assert!(card.cx.debug_bounds("idle-resume-card").is_none());
}

/// Press `keys` while the card asks under `behavior`: what went out.
fn answer_by_key(
    cx: &mut TestAppContext,
    behavior: crate::settings::ComposerSendBehavior,
    keys: &str,
) -> (Vec<(String, String, String)>, String, Phase) {
    let mut card = card(cx);
    card.session("claude-code", 182_400, 3 * HOUR_MS);
    card.type_and_send(DRAFT);
    card.press(behavior, keys);
    (card.runs(), card.draft(), card.phase())
}

// Under either send setting Enter answers the card; it never adds a line.

#[gpui::test]
fn enter_compacts(cx: &mut TestAppContext) {
    let (runs, draft, phase) =
        answer_by_key(cx, crate::settings::ComposerSendBehavior::Enter, "enter");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "/compact");
    assert_eq!(draft, "", "queued, no new line");
    assert!(matches!(phase, Phase::Compacting { .. }));
}

#[gpui::test]
fn enter_compacts_under_the_chord_send_setting(cx: &mut TestAppContext) {
    let (runs, draft, phase) =
        answer_by_key(cx, crate::settings::ComposerSendBehavior::ModEnter, "enter");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "/compact");
    assert_eq!(draft, "", "queued, no new line");
    assert!(matches!(phase, Phase::Compacting { .. }));
}

#[gpui::test]
fn the_send_chord_keeps_the_full_context(cx: &mut TestAppContext) {
    let chord = crate::settings::platform_combo("mod-enter");
    let (runs, _, phase) = answer_by_key(cx, crate::settings::ComposerSendBehavior::Enter, &chord);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, DRAFT);
    assert_eq!(phase, Phase::Idle);
}

#[gpui::test]
fn the_send_chord_keeps_the_full_context_under_the_chord_setting(cx: &mut TestAppContext) {
    let chord = crate::settings::platform_combo("mod-enter");
    let (runs, _, phase) =
        answer_by_key(cx, crate::settings::ComposerSendBehavior::ModEnter, &chord);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, DRAFT);
    assert_eq!(phase, Phase::Idle);
}

#[gpui::test]
fn escape_cancels_and_keeps_the_draft(cx: &mut TestAppContext) {
    let (runs, draft, phase) =
        answer_by_key(cx, crate::settings::ComposerSendBehavior::Enter, "escape");
    assert!(runs.is_empty(), "nothing sent");
    assert_eq!(draft, DRAFT);
    assert_eq!(phase, Phase::Idle);
}

#[gpui::test]
fn escape_closes_the_more_menu_first(cx: &mut TestAppContext) {
    let mut card = card(cx);
    card.session("claude-code", 182_400, 3 * HOUR_MS);
    card.type_and_send(DRAFT);
    card.click("idle-resume-more");
    assert!(card.with_composer(|composer, _| composer.idle_resume.more.is_open()));
    card.press(crate::settings::ComposerSendBehavior::Enter, "escape");
    assert!(matches!(card.phase(), Phase::Asking { .. }), "still asking");
    assert!(!card.with_composer(|composer, _| composer.idle_resume.more.is_open()));
    card.press(crate::settings::ComposerSendBehavior::Enter, "escape");
    assert_eq!(card.phase(), Phase::Idle);
    assert_eq!(card.draft(), DRAFT);
    assert!(card.runs().is_empty());
}

#[gpui::test]
fn without_the_card_enter_follows_the_send_setting(cx: &mut TestAppContext) {
    let mut card = card(cx);
    card.session("claude-code", 40_000, 3 * HOUR_MS);
    card.with_composer(|composer, cx| {
        composer
            .input
            .update(cx, |input, cx| input.set_text(DRAFT, cx));
    });
    card.press(crate::settings::ComposerSendBehavior::ModEnter, "enter");
    assert!(
        card.runs().is_empty(),
        "Enter adds a line under the chord setting"
    );
    assert_eq!(card.draft(), format!("{DRAFT}\n"));
}
