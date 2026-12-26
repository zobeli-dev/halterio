//! ⌘↩ on the new-session canvas: start the session and stay on the canvas
//! (`docs/design/inbox.md`, T6). The send itself is `Composer::send_routed`; what
//! lives here is what a send needs once the canvas has moved on without it.

/// Toast for a failed background send seen from another chat. The canvas's own
/// banner carries the reason.
pub(super) const FAILED: &str =
    "A background session didn’t start. Its prompt is back on the new session page.";

/// The canvas after a background send failed. The user may have typed the next
/// prompt by then, so the failed one goes above it instead of replacing it.
pub(super) fn restored_draft(failed: &str, newer: &str) -> String {
    if newer.is_empty() {
        failed.to_string()
    } else {
        format!("{failed}\n\n{newer}")
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    struct Canvas {
        composer: Entity<Composer>,
        state: Entity<AppState>,
        requests: tokio::sync::mpsc::Receiver<String>,
        replies: tokio::sync::mpsc::Sender<String>,
        events: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
        _runtime: tokio::runtime::Runtime,
        _subscription: gpui::Subscription,
    }

    fn canvas(cx: &mut gpui::TestAppContext) -> Canvas {
        // RpcClient::new spawns its reader on tokio. Current-thread, so replies
        // wake the send on the test scheduler's own thread.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let guard = runtime.enter();
        let (out, requests) = tokio::sync::mpsc::channel::<String>(64);
        let (replies, inbound) = tokio::sync::mpsc::channel::<String>(64);
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, _| {
            state.set_test_engine(crate::state::EngineHandle::from_test_client(
                halterio_rpc::RpcClient::new(out, inbound),
            ));
        });
        drop(guard);
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        let subscription = cx.update(|cx| {
            cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
                seen.borrow_mut().push(
                    match event {
                        ComposerEvent::NewThreadTransitionStarted => "transition",
                        ComposerEvent::Sent { .. } => "sent",
                        _ => "other",
                    }
                    .to_string(),
                );
            })
        });
        Canvas {
            composer,
            state,
            requests,
            replies,
            events,
            _runtime: runtime,
            _subscription: subscription,
        }
    }

    fn type_prompt(canvas: &Canvas, text: &str, cx: &mut gpui::TestAppContext) {
        canvas.composer.update(cx, |composer, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text(text, cx));
        });
    }

    fn frames(canvas: &mut Canvas) -> Vec<halterio_rpc::ClientFrame> {
        let mut frames = Vec::new();
        while let Ok(frame) = canvas.requests.try_recv() {
            frames.push(serde_json::from_str(&frame).unwrap());
        }
        frames
    }

    fn reply(canvas: &Canvas, frame: halterio_rpc::ClientFrame, result: Result<(), &str>) {
        let (ok, err) = match result {
            Ok(()) => (Some(serde_json::json!({})), None),
            Err(message) => (None, Some(message.to_string())),
        };
        canvas
            .replies
            .try_send(
                serde_json::to_string(&halterio_rpc::ServerFrame {
                    id: frame.id,
                    ok,
                    err,
                    ..Default::default()
                })
                .unwrap(),
            )
            .unwrap();
    }

    /// Replies cross tokio, so a test that answers has to let them through.
    fn settle(canvas: &Canvas, cx: &mut gpui::TestAppContext) {
        for _ in 0..4 {
            canvas
                ._runtime
                .block_on(async { tokio::task::yield_now().await });
            cx.run_until_parked();
        }
    }

    fn mutate_of(frames: &[halterio_rpc::ClientFrame]) -> &halterio_rpc::ClientFrame {
        frames
            .iter()
            .find(|frame| frame.method.as_deref() == Some(methods::MUTATE))
            .expect("createChat must reach the engine")
    }

    #[test]
    fn a_failed_prompt_goes_above_what_was_typed_since() {
        assert_eq!(restored_draft("first", ""), "first");
        assert_eq!(restored_draft("first", "second"), "first\n\nsecond");
    }

    #[gpui::test]
    fn the_chord_starts_the_session_and_stays_on_the_canvas(cx: &mut gpui::TestAppContext) {
        let mut canvas = canvas(cx);
        type_prompt(&canvas, "fix the build", cx);
        canvas
            .composer
            .update(cx, |composer, cx| composer.on_modified_submit(true, cx));
        cx.run_until_parked();

        canvas.state.read_with(cx, |state, _| {
            assert_eq!(state.selected_chat, None, "the canvas stays on screen");
        });
        canvas.composer.read_with(cx, |composer, cx| {
            assert!(composer.input.read(cx).text().is_empty());
            assert!(composer.current_key.is_empty());
            assert!(!composer.is_sending(), "the canvas must stay usable");
            assert!(!composer.launching_new_chat);
        });
        assert!(canvas.events.borrow().is_empty(), "no transcript to anchor");

        let frames = frames(&mut canvas);
        let create = mutate_of(&frames);
        assert_eq!(create.params["op"], "createChat");
        let chat_id = create.params["chatId"].as_str().unwrap().to_string();
        canvas.state.read_with(cx, |state, _| {
            assert!(state.send_pending(&chat_id, chrono::Utc::now()));
        });
    }

    #[gpui::test]
    fn enter_still_opens_the_session(cx: &mut gpui::TestAppContext) {
        let canvas = canvas(cx);
        type_prompt(&canvas, "fix the build", cx);
        canvas
            .composer
            .update(cx, |composer, cx| composer.on_submit(cx));
        cx.run_until_parked();

        canvas.state.read_with(cx, |state, _| {
            assert!(state.selected_chat.is_some());
        });
        assert_eq!(&*canvas.events.borrow(), &["transition", "sent"]);
    }

    #[gpui::test]
    fn the_chord_opens_nothing_on_a_chat_that_is_already_open(cx: &mut gpui::TestAppContext) {
        let mut canvas = canvas(cx);
        canvas.state.update(cx, |state, _| {
            state.selected_chat = Some("open".into());
        });
        type_prompt(&canvas, "and the tests", cx);
        canvas
            .composer
            .update(cx, |composer, cx| composer.on_modified_submit(true, cx));
        cx.run_until_parked();

        assert_eq!(&*canvas.events.borrow(), &["sent"], "an ordinary send");
        let frames = frames(&mut canvas);
        assert!(
            frames
                .iter()
                .all(|frame| frame.params["op"] != "createChat")
        );
    }

    /// A second prompt sent while the first is still creating its chat must
    /// not cancel the first: `send_task` holds one send at a time.
    #[gpui::test]
    fn two_quick_sends_both_land(cx: &mut gpui::TestAppContext) {
        let mut canvas = canvas(cx);
        for prompt in ["first", "second"] {
            type_prompt(&canvas, prompt, cx);
            canvas
                .composer
                .update(cx, |composer, cx| composer.on_modified_submit(true, cx));
            cx.run_until_parked();
        }
        let creates = frames(&mut canvas);
        assert_eq!(creates.len(), 2, "both prompts reach createChat");
        for create in creates {
            reply(&canvas, create, Ok(()));
        }
        settle(&canvas, cx);
        let prompts: Vec<_> = frames(&mut canvas)
            .into_iter()
            .filter(|frame| frame.method.as_deref() == Some(methods::QUEUE_COMMAND))
            .map(|frame| {
                frame.params["command"]["request"]["prompt"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(prompts, ["first", "second"]);
    }

    /// A send still creating its chat (a Cloud one waits minutes for its
    /// computer) survives a send in another chat, and only its own chat
    /// reads as sending meanwhile.
    #[gpui::test]
    fn a_send_waiting_on_its_chat_survives_a_send_elsewhere(cx: &mut gpui::TestAppContext) {
        let mut canvas = canvas(cx);
        type_prompt(&canvas, "first", cx);
        canvas
            .composer
            .update(cx, |composer, cx| composer.on_submit(cx));
        cx.run_until_parked();
        let first = mutate_of(&frames(&mut canvas)).clone();
        assert_eq!(first.params["op"], "createChat");
        // Back on the canvas while the first chat is still being created.
        canvas
            .state
            .update(cx, |state, cx| state.select_chat(None, cx));
        cx.run_until_parked();
        canvas.composer.read_with(cx, |composer, _| {
            assert!(!composer.is_sending(), "the canvas isn't the sending chat");
        });
        type_prompt(&canvas, "second", cx);
        canvas
            .composer
            .update(cx, |composer, cx| composer.on_submit(cx));
        cx.run_until_parked();
        let second = mutate_of(&frames(&mut canvas)).clone();
        reply(&canvas, second, Ok(()));
        reply(&canvas, first, Ok(()));
        settle(&canvas, cx);
        let mut prompts: Vec<_> = frames(&mut canvas)
            .into_iter()
            .filter(|frame| frame.method.as_deref() == Some(methods::QUEUE_COMMAND))
            .map(|frame| {
                frame.params["command"]["request"]["prompt"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        prompts.sort();
        assert_eq!(prompts, ["first", "second"], "neither send was dropped");
    }

    fn sent_text(frame: &halterio_rpc::ClientFrame) -> Option<String> {
        match frame.method.as_deref() {
            Some(methods::QUEUE_COMMAND) => frame.params["command"]["request"]["prompt"]
                .as_str()
                .map(str::to_string),
            Some(methods::QUEUE_MESSAGE) => frame.params["text"].as_str().map(str::to_string),
            _ => None,
        }
    }

    /// A follow-up typed while the first message is still creating its chat
    /// (a Cloud computer coming up) waits for it: it never reaches the
    /// engine first, goes out right after, and the chat never reads as
    /// undelivered meanwhile.
    #[gpui::test]
    fn a_follow_up_waits_for_the_first_message(cx: &mut gpui::TestAppContext) {
        let mut canvas = canvas(cx);
        type_prompt(&canvas, "first", cx);
        canvas
            .composer
            .update(cx, |composer, cx| composer.on_submit(cx));
        cx.run_until_parked();
        let create = mutate_of(&frames(&mut canvas)).clone();
        let chat_id = create.params["chatId"].as_str().unwrap().to_string();
        type_prompt(&canvas, "second", cx);
        canvas
            .composer
            .update(cx, |composer, cx| composer.on_submit(cx));
        cx.run_until_parked();
        canvas.composer.read_with(cx, |composer, _| {
            assert!(composer.failure.is_none(), "{:?}", composer.failure);
        });
        assert!(
            frames(&mut canvas).iter().all(|f| sent_text(f).is_none()),
            "nothing goes out before the chat exists"
        );
        // Long past the undelivered grace, the chat is still only pending.
        let later = chrono::Utc::now() + chrono::Duration::minutes(10);
        canvas.state.read_with(cx, |state, _| {
            assert!(state.send_pending(&chat_id, later));
            assert!(!state.send_undelivered(&chat_id, later));
        });

        reply(&canvas, create, Ok(()));
        settle(&canvas, cx);
        let first: Vec<_> = frames(&mut canvas)
            .into_iter()
            .filter(|f| sent_text(f).is_some())
            .collect();
        assert_eq!(first.len(), 1, "only the first message: {first:?}");
        assert_eq!(sent_text(&first[0]).as_deref(), Some("first"));
        reply(&canvas, first[0].clone(), Ok(()));
        settle(&canvas, cx);
        let second: Vec<_> = frames(&mut canvas)
            .into_iter()
            .filter(|f| sent_text(f).is_some())
            .collect();
        assert_eq!(second.len(), 1, "{second:?}");
        assert_eq!(sent_text(&second[0]).as_deref(), Some("second"));
        assert_eq!(second[0].params["chatId"], chat_id.as_str());
    }

    /// A failed send to a chat that's no longer on screen keeps its text as
    /// that chat's draft, never in the chat the person is in now.
    #[gpui::test]
    fn a_failed_send_restores_into_its_own_chat(cx: &mut gpui::TestAppContext) {
        let mut canvas = canvas(cx);
        canvas.state.update(cx, |state, cx| {
            state.selected_chat = Some("open".into());
            cx.notify();
        });
        cx.run_until_parked();
        type_prompt(&canvas, "hello", cx);
        canvas
            .composer
            .update(cx, |composer, cx| composer.on_submit(cx));
        cx.run_until_parked();
        let sent = frames(&mut canvas)
            .into_iter()
            .find(|f| sent_text(f).is_some())
            .expect("the message");
        // The person moves to another chat and starts typing there.
        canvas.state.update(cx, |state, cx| {
            state.selected_chat = Some("other".into());
            cx.notify();
        });
        cx.run_until_parked();
        type_prompt(&canvas, "unrelated draft", cx);
        reply(&canvas, sent, Err("no room"));
        settle(&canvas, cx);
        canvas.composer.read_with(cx, |composer, cx| {
            assert_eq!(composer.current_key, "other");
            assert_eq!(composer.input.read(cx).text(), "unrelated draft");
            assert_eq!(
                composer.drafts.get("open").map(String::as_str),
                Some("hello")
            );
        });
    }

    /// The next prompt, typed while the first one failed, must survive.
    #[gpui::test]
    fn a_failure_keeps_the_next_prompt(cx: &mut gpui::TestAppContext) {
        let mut canvas = canvas(cx);
        type_prompt(&canvas, "first", cx);
        canvas
            .composer
            .update(cx, |composer, cx| composer.on_modified_submit(true, cx));
        cx.run_until_parked();
        type_prompt(&canvas, "second", cx);

        // createChat's failure isn't fatal off Cloud, so fail the Run command.
        let create = frames(&mut canvas).remove(0);
        reply(&canvas, create, Ok(()));
        settle(&canvas, cx);
        let queued = frames(&mut canvas)
            .into_iter()
            .find(|frame| frame.method.as_deref() == Some(methods::QUEUE_COMMAND))
            .expect("the run command");
        let chat_id = queued.params["chatId"].as_str().unwrap().to_string();
        reply(&canvas, queued, Err("no room"));
        settle(&canvas, cx);
        let delete = frames(&mut canvas).remove(0);
        reply(&canvas, delete, Ok(()));
        settle(&canvas, cx);

        canvas.composer.read_with(cx, |composer, cx| {
            assert_eq!(composer.input.read(cx).text(), "first\n\nsecond");
            assert!(composer.failure.is_some());
            assert_eq!(composer.failure_key.as_deref(), Some(""));
        });
        canvas.state.read_with(cx, |state, _| {
            assert!(!state.send_pending(&chat_id, chrono::Utc::now()));
            assert_eq!(state.selected_chat, None);
        });
    }

    /// ⌘↩ during dictation has to remember its route until the transcript lands.
    #[gpui::test]
    fn dictation_remembers_the_route_of_the_chord_that_ended_it(cx: &mut gpui::TestAppContext) {
        let canvas = canvas(cx);
        canvas.composer.update(cx, |composer, cx| {
            composer.input.update(cx, |input, cx| {
                input.set_text("dictated", cx);
                input.dictation.begin("dictated", 0..0);
            });
            composer.on_modified_submit(true, cx);
            assert!(composer.dictation_sends_in_background);
            composer.on_submit(cx);
            assert!(!composer.dictation_sends_in_background, "the last key wins");
        });
    }
}
