//! Debug mode at the composer: the bug button beside the attachment button
//! arms the next message of this draft (the chat key, `""` for the new-session
//! canvas) to go out as a debugging task. The send puts
//! [`halterio_proto::debug_mode::BLOCK`] in front of the prompt and disarms it;
//! a send that fails hands the switch back with the text. While armed, a
//! "Debug" chip sits in the composer's chip row (a click disarms it), and the
//! transcript draws the same chip in place of the block ([`extract_badge`]).
//! The button is on the full composer only: on the one-line pill it would
//! push the text under that pill's minimum width.

use gpui::{AnyElement, Context, div, prelude::*, px};

use super::Composer;
use crate::icons::{self, icon};
use crate::theme::Theme;

/// The chip's label, in the composer and in the transcript.
pub(crate) const LABEL: &str = "Debug";
pub(crate) const BUTTON_LABEL: &str = "Debug mode";
pub(crate) const TOOLTIP_OFF: &str =
    "Debug mode: ask the agent to observe, reproduce, investigate, fix and verify";
pub(crate) const TOOLTIP_ON: &str = "Debug mode is on for this message. Click to turn it off";

fn badge() -> crate::badges::MessageBadge {
    crate::badges::MessageBadge {
        icon: icons::ACTION_DEBUG,
        label: LABEL.into(),
        details: Vec::new(),
    }
}

/// [`crate::badges::Extractor`] for the debug-mode block at a message's start.
pub(crate) fn extract_badge(text: &str) -> Option<(String, crate::badges::MessageBadge)> {
    let rest = halterio_proto::debug_mode::unwrap(text)?;
    Some((rest.to_string(), badge()))
}

/// Whether `text` leads with a selected command or skill, or a typed
/// `/name` in the command grammar: what the engine routes as a native
/// command (`sessions.rs::native_command`) when nothing is in front of it.
pub(crate) fn leads_with_command(text: &str) -> bool {
    use halterio_proto::invocation;
    let linked = invocation::invocation_links(text)
        .into_iter()
        .next()
        .is_some_and(|(range, _)| {
            text[..range.start]
                .trim_matches([' ', '\t', '\r', '\n'])
                .is_empty()
        });
    linked
        || invocation::leading_command(text)
            .is_some_and(|(name, _)| invocation::valid_skill_command_name(name))
}

impl Composer {
    /// Whether the message being written here goes out in debug mode.
    pub fn debug_mode(&self) -> bool {
        self.debug_mode.contains(&self.current_key)
    }

    /// Arm or disarm debug mode for the message being written here.
    pub fn set_debug_mode(&mut self, on: bool, cx: &mut Context<Self>) {
        let key = self.current_key.clone();
        let changed = if on {
            self.debug_mode.insert(key)
        } else {
            self.debug_mode.remove(&key)
        };
        if changed {
            cx.notify();
        }
    }

    /// `text` as it goes out from the chat `key`: wrapped when debug mode is
    /// armed there, which the send then uses up. A message that leads with a
    /// command or skill goes out as typed and leaves the switch armed: the
    /// block in front would turn the command into model input.
    pub(super) fn take_debug_mode(&mut self, key: &str, text: String) -> (String, bool) {
        if leads_with_command(&text) {
            return (text, false);
        }
        if self.debug_mode.remove(key) {
            (halterio_proto::debug_mode::wrap(&text), true)
        } else {
            (text, false)
        }
    }

    /// A failed send gives the switch back to the draft it came from.
    pub(super) fn restore_debug_mode(&mut self, key: &str, armed: bool) {
        if armed {
            self.debug_mode.insert(key.to_string());
        }
    }

    /// The button beside the attachment one. Hidden while a queued message is
    /// being edited: that save doesn't go through the send.
    pub(super) fn render_debug_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.editing_queued.is_some() {
            return None;
        }
        let on = self.debug_mode();
        let theme = Theme::of(cx).clone();
        Some(
            div()
                .id("composer-debug")
                .debug_selector(|| "composer-debug".into())
                .size(px(28.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .when(on, |el| el.bg(theme.accent.opacity(0.16)))
                .hover(move |style| {
                    style.bg(if on {
                        theme.accent.opacity(0.24)
                    } else {
                        crate::theme::ink(0.10)
                    })
                })
                .role(gpui::Role::Button)
                .aria_label(BUTTON_LABEL)
                .tab_index(0)
                .focus_visible(move |style| style.border_1().border_color(theme.accent))
                .tooltip(crate::settings::widgets::text_tooltip(if on {
                    TOOLTIP_ON
                } else {
                    TOOLTIP_OFF
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_debug_mode(!on, cx);
                    let focus = gpui::Focusable::focus_handle(this.input.read(cx), cx);
                    window.focus(&focus, cx);
                }))
                .child(icon(icons::ACTION_DEBUG).size(px(16.0)).text_color(if on {
                    theme.accent
                } else {
                    theme.text_muted
                }))
                .into_any_element(),
        )
    }

    /// Whether the chip row carries the "Debug" chip; its height counts it.
    pub(super) fn debug_chip_shown(&self) -> bool {
        self.debug_mode() && self.editing_queued.is_none()
    }

    /// The "Debug" chip for the composer's chip row, while armed.
    pub(super) fn render_debug_chip(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.debug_chip_shown() {
            return None;
        }
        Some(
            crate::badges::render("composer-debug-chip", &badge(), theme)
                .debug_selector(|| "composer-debug-chip".into())
                .cursor_pointer()
                .tooltip(crate::settings::widgets::text_tooltip(TOOLTIP_ON))
                .on_click(cx.listener(|this, _, _, cx| this.set_debug_mode(false, cx)))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    struct Session {
        composer: Entity<Composer>,
        state: Entity<AppState>,
        requests: tokio::sync::mpsc::Receiver<String>,
        replies: tokio::sync::mpsc::Sender<String>,
        runtime: tokio::runtime::Runtime,
        /// The message ids of the sends, in order.
        sent: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
        _subscription: gpui::Subscription,
    }

    /// A composer on an open session, its engine a pair of channels.
    fn session(cx: &mut gpui::TestAppContext) -> Session {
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
            state.selected_chat = Some("open".into());
        });
        drop(guard);
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = sent.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
                if let ComposerEvent::Sent { message_id, .. } = event {
                    seen.borrow_mut().push(message_id.clone());
                }
            })
        });
        Session {
            composer,
            state,
            requests,
            replies,
            runtime,
            sent,
            _subscription,
        }
    }

    fn send(session: &Session, text: &str, cx: &mut gpui::TestAppContext) {
        session.composer.update(cx, |composer, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text(text, cx));
            composer.on_submit(cx);
        });
        cx.run_until_parked();
    }

    /// The prompts sent since the last look. Every request is answered, so
    /// the next send in the chat isn't left waiting behind it.
    fn prompts(session: &mut Session, cx: &mut gpui::TestAppContext) -> Vec<String> {
        let mut prompts = Vec::new();
        while let Ok(frame) = session.requests.try_recv() {
            let frame: halterio_rpc::ClientFrame = serde_json::from_str(&frame).unwrap();
            session
                .replies
                .try_send(
                    serde_json::to_string(&halterio_rpc::ServerFrame {
                        id: frame.id,
                        ok: Some(serde_json::json!({})),
                        ..Default::default()
                    })
                    .unwrap(),
                )
                .unwrap();
            // A run goes out as a command; one behind a busy turn waits in
            // the session's queue.
            let text = match frame.method.as_deref() {
                Some(methods::QUEUE_COMMAND) => {
                    frame.params["command"]["request"]["prompt"].as_str()
                }
                Some(methods::QUEUE_MESSAGE) => frame.params["text"].as_str(),
                _ => None,
            };
            prompts.extend(text.map(str::to_string));
        }
        // Replies cross tokio.
        for _ in 0..4 {
            session
                .runtime
                .block_on(async { tokio::task::yield_now().await });
            cx.run_until_parked();
        }
        prompts
    }

    #[gpui::test]
    fn an_armed_send_carries_the_block_and_the_next_one_does_not(cx: &mut gpui::TestAppContext) {
        let mut session = session(cx);
        session
            .composer
            .update(cx, |composer, cx| composer.set_debug_mode(true, cx));
        send(&session, "the build hangs", cx);
        session.composer.read_with(cx, |composer, _| {
            assert!(!composer.debug_mode(), "the send uses the switch up");
        });
        assert_eq!(
            prompts(&mut session, cx),
            [halterio_proto::debug_mode::wrap("the build hangs")]
        );
        // That turn is over; the next message goes out as typed.
        let first = session.sent.borrow()[0].clone();
        session
            .state
            .update(cx, |state, _| state.end_pending_send("open", &first));
        send(&session, "and the tests", cx);
        assert_eq!(prompts(&mut session, cx), ["and the tests"]);
    }

    #[gpui::test]
    fn a_failed_send_gives_the_switch_back_with_the_text(cx: &mut gpui::TestAppContext) {
        let mut session = session(cx);
        session
            .composer
            .update(cx, |composer, cx| composer.set_debug_mode(true, cx));
        send(&session, "the build hangs", cx);
        while let Ok(frame) = session.requests.try_recv() {
            let frame: halterio_rpc::ClientFrame = serde_json::from_str(&frame).unwrap();
            session
                .replies
                .try_send(
                    serde_json::to_string(&halterio_rpc::ServerFrame {
                        id: frame.id,
                        err: Some("the host is gone".into()),
                        ..Default::default()
                    })
                    .unwrap(),
                )
                .unwrap();
        }
        for _ in 0..4 {
            session
                .runtime
                .block_on(async { tokio::task::yield_now().await });
            cx.run_until_parked();
        }
        session.composer.read_with(cx, |composer, cx| {
            assert_eq!(composer.input.read(cx).text(), "the build hangs");
            assert!(composer.debug_mode());
        });
    }

    #[gpui::test]
    fn an_unarmed_send_goes_out_as_typed(cx: &mut gpui::TestAppContext) {
        let mut session = session(cx);
        send(&session, "the build hangs", cx);
        assert_eq!(prompts(&mut session, cx), ["the build hangs"]);
    }

    #[gpui::test]
    fn the_switch_belongs_to_the_draft_it_was_set_on(cx: &mut gpui::TestAppContext) {
        let session = session(cx);
        session.composer.update(cx, |composer, cx| {
            composer.set_debug_mode(true, cx);
            assert!(composer.debug_mode());
            composer.current_key = "another".into();
            assert!(!composer.debug_mode());
            composer.current_key = "open".into();
            assert!(composer.debug_mode());
        });
    }

    #[gpui::test]
    fn editing_a_debug_message_gives_back_its_words_with_the_switch_on(
        cx: &mut gpui::TestAppContext,
    ) {
        let session = session(cx);
        session.composer.update(cx, |composer, cx| {
            composer.begin_message_edit(
                "open".into(),
                "u1".into(),
                "dev".into(),
                halterio_proto::debug_mode::wrap("the build hangs"),
                cx,
            );
            assert_eq!(composer.input.read(cx).text(), "the build hangs");
            assert!(composer.debug_mode());
            // Cancel: the draft before the edit, and its switch, come back.
            assert!(composer.cancel_message_edit(cx));
            assert!(!composer.debug_mode());
        });
    }

    #[gpui::test]
    fn a_leading_command_goes_out_as_typed_and_keeps_the_switch(cx: &mut gpui::TestAppContext) {
        let mut session = session(cx);
        session
            .composer
            .update(cx, |composer, cx| composer.set_debug_mode(true, cx));
        send(&session, "/compact", cx);
        assert_eq!(prompts(&mut session, cx), ["/compact"]);
        session.composer.read_with(cx, |composer, _| {
            assert!(composer.debug_mode(), "the switch waits for the next message");
        });
    }

    #[test]
    fn commands_and_skills_at_the_start_are_not_wrapped() {
        use halterio_proto::invocation::Invocation;
        assert!(leads_with_command("/compact"));
        assert!(leads_with_command("\n  /review the tests"));
        let link = Invocation::Command {
            name: "review".into(),
        }
        .link();
        assert!(leads_with_command(&format!("{link} the tests")));
        assert!(!leads_with_command("the build hangs"));
        assert!(!leads_with_command("/tmp/app/main.rs panics"));
        assert!(!leads_with_command(&format!("look: {link}")));
    }

    #[gpui::test]
    fn moving_the_draft_to_a_new_session_moves_the_switch(cx: &mut gpui::TestAppContext) {
        let session = session(cx);
        session.composer.update(cx, |composer, cx| {
            composer.set_debug_mode(true, cx);
            composer.move_draft("open", "fresh", cx);
            assert!(!composer.debug_mode(), "the old session is no longer armed");
            composer.current_key = "fresh".into();
            assert!(composer.debug_mode());
        });
    }

    #[gpui::test]
    fn saving_an_edited_debug_queue_row_puts_the_block_back(cx: &mut gpui::TestAppContext) {
        let mut session = session(cx);
        session.composer.update(cx, |composer, cx| {
            composer.editing_queued = Some("q1".into());
            composer.queue_edit_lease_id = Some("lease".into());
            composer.queue_edit_chat_id = Some("open".into());
            composer.queue_edit_host_device_id = Some("dev".into());
            composer.queue_edit_debug = true;
            composer
                .input
                .update(cx, |input, cx| input.set_text("the build hangs on CI", cx));
            assert!(composer.commit_queue_edit(cx));
        });
        cx.run_until_parked();
        for _ in 0..4 {
            session
                .runtime
                .block_on(async { tokio::task::yield_now().await });
            cx.run_until_parked();
        }
        let mut saved = None;
        while let Ok(frame) = session.requests.try_recv() {
            let frame: halterio_rpc::ClientFrame = serde_json::from_str(&frame).unwrap();
            if frame.method.as_deref() == Some(methods::FINISH_QUEUED_MESSAGE_EDIT) {
                saved = frame.params["text"].as_str().map(str::to_string);
            }
        }
        assert_eq!(
            saved.as_deref(),
            Some(halterio_proto::debug_mode::wrap("the build hangs on CI").as_str())
        );
    }

    #[test]
    fn the_transcript_shows_a_chip_for_the_block() {
        let sent = halterio_proto::debug_mode::wrap("why does it hang");
        let (text, badges) = crate::badges::split(&sent);
        assert_eq!(text, "why does it hang");
        assert_eq!(badges.len(), 1);
        assert_eq!(badges[0].label.as_ref(), LABEL);
        assert!(badges[0].details.is_empty());
    }

    #[test]
    fn a_debug_message_with_review_comments_shows_both_chips() {
        let comments = vec![crate::comments::ReviewComment::new(
            "a.rs",
            crate::comments::CommentSide::New,
            3,
            "this panics",
        )];
        let sent =
            halterio_proto::debug_mode::wrap(&crate::comments::with_comments("look", &comments));
        let (text, badges) = crate::badges::split(&sent);
        assert_eq!(text, "look");
        let labels: Vec<_> = badges.iter().map(|b| b.label.to_string()).collect();
        assert_eq!(labels, ["1 comment", LABEL]);
    }
}
