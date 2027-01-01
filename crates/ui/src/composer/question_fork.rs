//! Answer an agent's question two ways (IM40). The question panel offers
//! "Answer two ways" for one question with two or more options to pick one
//! from ([`halterio_proto::question_fork::offers_second_answer`]). Armed, a
//! pick no longer sends at once: the person picks this session's answer as
//! usual and a second option with its "Fork" button, then "Answer both".
//!
//! The fork comes first: `ForkChatAt` at the turn's user message, in a new
//! worktree unless the person chose the session's own checkout. Arming asks
//! the host once for the checkout's diff (`GetCheckoutDiff`): uncommitted
//! changes, which a new worktree leaves behind, or an answer not known yet,
//! offer the session's checkout; a folder that isn't a git checkout forks in
//! place. Only hosts that advertise
//! [`capabilities::QUESTION_FORK_V1`] are offered it: an older one refuses
//! to fork a turn that waits on a question. Only once the fork exists does the session get its own answer,
//! through the ordinary `RespondInput`: answered, the turn streams again and
//! a fork of it would be refused. The shell then opens the fork beside the
//! session and sends it [`halterio_proto::question_fork::fork_prompt`]
//! (`crate::shell::question_forks`).

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use halterio_doc::{MessagePart, MessageRole, SessionMessageEntry};
use halterio_proto::{UserInputAnswer, UserInputQuestion};
use halterio_proto::workspace::capabilities;
use halterio_rpc::methods;

use super::{Composer, ComposerEvent, Wizard, WizardStep};
use crate::icons::{self, icon};
use crate::theme::Theme;

pub(crate) const TOGGLE_ON: &str = "Answer two ways";
pub(crate) const TOGGLE_OFF: &str = "Answer one way";
pub(crate) const TOGGLE_TOOLTIP: &str =
    "Give this session one answer and try another in a fork beside it";
pub(crate) const HINT: &str =
    "Pick the answer for this session, then one to try in a fork beside it.";
pub(crate) const FORK_PICK: &str = "Fork";
pub(crate) const FORK_PICK_TOOLTIP: &str = "Try this answer in a fork";
pub(crate) const SUBMIT: &str = "Answer both";
pub(crate) const SUBMITTING: &str = "Forking…";
pub(crate) const WORKTREE_NOTE: &str = "The fork starts in a new worktree from the last commit. Your uncommitted changes stay in this checkout.";
pub(crate) const UNKNOWN_CHECKOUT_NOTE: &str = "The fork starts in a new worktree from the last commit. Uncommitted changes in this checkout stay behind.";
pub(crate) const SAME_CHECKOUT_NOTE: &str = "The fork works in this checkout, beside this session.";
pub(crate) const NOT_GIT_NOTE: &str =
    "This folder isn’t a git checkout, so the fork works in it, beside this session.";
pub(crate) const USE_SAME_CHECKOUT: &str = "Fork in this checkout instead";
pub(crate) const USE_WORKTREE: &str = "Use a new worktree";

/// The panel's two-way answer, for the question `request_id`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TwoWays {
    pub request_id: String,
    /// The option the fork answers with.
    pub second: Option<usize>,
    /// Fork in the session's own checkout instead of a new worktree.
    pub same_checkout: bool,
    /// What the host said of the session's checkout when the panel armed.
    pub checkout: Checkout,
    /// The fork was asked for and hasn't answered.
    pub forking: bool,
    /// Why the last fork didn't happen.
    pub error: Option<String>,
}

/// The session's checkout, as `GetCheckoutDiff` found it when the panel armed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Checkout {
    /// Not answered yet, or the host couldn't say: the choice is offered.
    #[default]
    Unknown,
    /// Nothing uncommitted: a new worktree leaves nothing behind.
    Clean,
    /// Uncommitted changes, which a new worktree leaves behind.
    Dirty,
    /// The folder isn't a git checkout: the fork can only work in it.
    NotGit,
}

/// The user message of the turn that asked `request_id`: where the fork is
/// cut. `None` when the question isn't in `transcript`.
pub(crate) fn anchor(transcript: &[SessionMessageEntry], request_id: &str) -> Option<String> {
    let asked = transcript.iter().position(|entry| {
        entry.parts.iter().any(
            |part| matches!(part, MessagePart::Input { request_id: id, .. } if id == request_id),
        )
    })?;
    transcript[..asked]
        .iter()
        .rev()
        .find(|entry| entry.role == MessageRole::User)
        .map(|entry| entry.id.clone())
}

/// What a submit sends both ways: the session's answers and the fork's
/// option label. `None` until the fork has an option that differs from the
/// session's own answer.
pub(crate) fn choice(wizard: &Wizard, two: &TwoWays) -> Option<(Vec<UserInputAnswer>, String)> {
    let second = distinct_fork_option(wizard, two, wizard.typed.first()?)?;
    Some((wizard.answers(), second.to_owned()))
}

/// Check the live editor when painting the button. The wizard only stores
/// the text when advancing, so a saved pick can be hidden by a newer edit.
fn distinct_fork_option<'a>(wizard: &'a Wizard, two: &TwoWays, typed: &str) -> Option<&'a str> {
    let question = wizard.questions.first()?;
    let second = question.options.get(two.second?)?;
    let first = Wizard::written_answer(question, typed).or_else(|| {
        let ix = *wizard.picked.first()?.first()?;
        question.options.get(ix).map(String::as_str)
    })?;
    (!first.trim().is_empty() && first.trim() != second.trim()).then_some(second)
}

/// The step a pick takes while two ways are armed: it never sends at once.
fn armed_step(step: WizardStep) -> WizardStep {
    match step {
        WizardStep::AutoAdvance => WizardStep::Stay,
        other => other,
    }
}

impl Composer {
    /// Whether the panel offers "Answer two ways": a main session's single
    /// pick from two or more options, on a host that can fork it.
    pub(super) fn question_fork_offered(&self, cx: &gpui::App) -> bool {
        let state = self.state.read(cx);
        !self.side_chat
            && state.selected_chat.as_deref().is_some_and(|chat| {
                state.chat_host_supports(chat, capabilities::QUESTION_FORK_V1)
            })
            && self.wizard.as_ref().is_some_and(|wizard| {
                halterio_proto::question_fork::offers_second_answer(&wizard.questions)
            })
    }

    /// Whether the fork is being made: the session's answer is fixed.
    pub(super) fn question_forking(&self) -> bool {
        self.two_ways().is_some_and(|two| two.forking)
    }

    /// The armed two-way answer of the question on screen.
    pub(crate) fn two_ways(&self) -> Option<&TwoWays> {
        let wizard = self.wizard.as_ref()?;
        self.question_fork
            .as_ref()
            .filter(|two| two.request_id == wizard.request_id)
    }

    fn two_ways_mut(&mut self) -> Option<&mut TwoWays> {
        let request = self.wizard.as_ref()?.request_id.clone();
        self.question_fork
            .as_mut()
            .filter(|two| two.request_id == request)
    }

    /// Arm or disarm the two-way answer.
    pub(crate) fn toggle_two_ways(&mut self, cx: &mut Context<Self>) {
        if self.two_ways().is_some_and(|two| two.forking) {
            return;
        }
        if self.two_ways().is_some() {
            self.question_fork = None;
            cx.notify();
            return;
        }
        if !self.question_fork_offered(cx) {
            return;
        }
        let Some(wizard) = self.wizard.as_ref() else {
            return;
        };
        // A pick just made would otherwise send on its own.
        self.advance_task = None;
        self.question_fork = Some(TwoWays {
            request_id: wizard.request_id.clone(),
            ..TwoWays::default()
        });
        self.check_question_fork_checkout(cx);
        cx.notify();
    }

    /// Ask the session's host, once, whether its checkout has uncommitted
    /// changes or is no git checkout at all.
    fn check_question_fork_checkout(&mut self, cx: &mut Context<Self>) {
        let Some(request_id) = self.two_ways().map(|two| two.request_id.clone()) else {
            return;
        };
        let state = self.state.read(cx);
        let (Some(engine), Some(chat)) = (state.engine().cloned(), state.selected_chat_row())
        else {
            return;
        };
        let Some(cwd) = chat.cwd.clone() else {
            return;
        };
        let known_checkout = chat.checkout_id.is_some();
        let mut params = serde_json::json!({ "cwd": cwd });
        if state.local_device_id.as_deref() != Some(chat.device_id.as_str()) {
            params["targetDeviceId"] = chat.device_id.clone().into();
        }
        cx.spawn(async move |this, cx| {
            let diff = engine
                .client()
                .call_as::<halterio_proto::CheckoutDiff>(methods::GET_CHECKOUT_DIFF, params)
                .await;
            let checkout = match diff {
                Ok(diff) if diff.additions + diff.deletions > 0 || !diff.files.is_empty() => {
                    Checkout::Dirty
                }
                Ok(_) => Checkout::Clean,
                // No checkout to diff, and the session never had one.
                Err(_) if !known_checkout => Checkout::NotGit,
                Err(error) => {
                    crate::user_error::log("check the session’s checkout", &error);
                    Checkout::Unknown
                }
            };
            this.update(cx, |this, cx| {
                this.set_question_fork_checkout(&request_id, checkout, cx)
            })
            .ok();
        })
        .detach();
    }

    /// What the host said of the checkout, for the question `request_id`.
    pub(crate) fn set_question_fork_checkout(
        &mut self,
        request_id: &str,
        checkout: Checkout,
        cx: &mut Context<Self>,
    ) {
        if let Some(two) = self
            .question_fork
            .as_mut()
            .filter(|two| two.request_id == request_id && !two.forking)
        {
            two.checkout = checkout;
            if checkout == Checkout::NotGit {
                two.same_checkout = true;
            }
            cx.notify();
        }
    }

    fn set_same_checkout(&mut self, same: bool, cx: &mut Context<Self>) {
        if let Some(two) = self.two_ways_mut() {
            two.same_checkout = same;
            cx.notify();
        }
    }

    /// The fork's option: `ix`, or none when it already was. The session's
    /// own pick can't be the fork's too.
    pub(crate) fn pick_second(&mut self, ix: usize, cx: &mut Context<Self>) {
        let session_pick = self
            .wizard
            .as_ref()
            .is_some_and(|wizard| wizard.is_picked(ix));
        let Some(two) = self.two_ways_mut() else {
            return;
        };
        if two.forking || session_pick {
            return;
        }
        two.second = if two.second == Some(ix) {
            None
        } else {
            Some(ix)
        };
        two.error = None;
        cx.notify();
    }

    /// After the session's pick `ix`: armed, it waits for "Answer both", and
    /// it takes the option back from the fork.
    pub(super) fn two_ways_after_pick(&mut self, ix: usize, step: WizardStep) -> WizardStep {
        match self.two_ways_mut() {
            Some(two) => {
                if two.second == Some(ix) {
                    two.second = None;
                }
                armed_step(step)
            }
            None => step,
        }
    }

    /// The submit button's label and whether it can submit, armed or not.
    /// `typed` is the panel's input as it stands: a submit takes it as the
    /// session's answer.
    pub(super) fn two_ways_submit(
        &self,
        label: &'static str,
        can_advance: bool,
        typed: &str,
    ) -> (&'static str, bool) {
        match (self.two_ways(), self.wizard.as_ref()) {
            (Some(two), _) if two.forking => (SUBMITTING, false),
            (Some(two), Some(wizard)) => {
                (SUBMIT, distinct_fork_option(wizard, two, typed).is_some())
            }
            _ => (label, can_advance),
        }
    }

    /// A submit while armed: fork first, then answer. `true` when it took
    /// the submit (the panel stays until the fork answers).
    pub(super) fn start_question_fork(
        &mut self,
        answers: &[UserInputAnswer],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(two) = self.two_ways().cloned() else {
            return false;
        };
        if two.forking {
            return true;
        }
        let Some(wizard) = self.wizard.as_ref() else {
            return false;
        };
        let Some((_, second)) = choice(wizard, &two) else {
            // Armed but not both picked: nothing goes out yet.
            return true;
        };
        let Some(question) = wizard.questions.first().cloned() else {
            return false;
        };
        let request_id = wizard.request_id.clone();
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return true;
        };
        let Some(source) = state.selected_chat_row().cloned() else {
            return false;
        };
        let Some(message_id) = anchor(&state.transcript, &request_id) else {
            self.question_fork_failed(
                &request_id,
                "Couldn’t find the message this question answers.".into(),
                cx,
            );
            return true;
        };
        let params = serde_json::json!({
            "chatId": uuid::Uuid::new_v4().to_string(),
            "sourceChatId": source.id,
            "messageId": message_id,
            "parentChatId": source.parent_chat_id.clone().unwrap_or_else(|| source.id.clone()),
            "worktree": !two.same_checkout,
            "targetDeviceId": source.device_id,
        });
        if let Some(two) = self.two_ways_mut() {
            two.forking = true;
            two.error = None;
        }
        self.advance_task = None;
        let answers = answers.to_vec();
        let source_id = source.id.clone();
        cx.spawn(async move |this, cx| {
            let made = engine
                .client()
                .call_as::<halterio_proto::Chat>(methods::FORK_CHAT_AT, params)
                .await;
            this.update(cx, |this, cx| match made {
                Ok(fork) => this
                    .question_forked(source_id, request_id, answers, &question, &second, fork, cx),
                Err(error) => this.question_fork_failed(
                    &request_id,
                    crate::user_error::rpc("start the fork", &error),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
        cx.notify();
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn question_forked(
        &mut self,
        source: String,
        request_id: String,
        answers: Vec<UserInputAnswer>,
        question: &UserInputQuestion,
        second: &str,
        fork: halterio_proto::Chat,
        cx: &mut Context<Self>,
    ) {
        if self
            .question_fork
            .as_ref()
            .is_some_and(|two| two.request_id == request_id)
        {
            self.question_fork = None;
        }
        // The session's own answer, the ordinary way: from the panel when it
        // is still on screen, else straight to the session it came from.
        let on_screen = self
            .wizard
            .as_ref()
            .is_some_and(|wizard| wizard.request_id == request_id)
            && self.current_key == source;
        if on_screen {
            self.wizard_finish(answers, cx);
        } else {
            self.send_input_answer(source.clone(), request_id, answers, cx);
        }
        cx.emit(ComposerEvent::QuestionForked {
            source_chat_id: source,
            chat: fork,
            prompt: halterio_proto::question_fork::fork_prompt(question, second),
        });
        cx.notify();
    }

    fn question_fork_failed(&mut self, request_id: &str, message: String, cx: &mut Context<Self>) {
        if let Some(two) = self
            .question_fork
            .as_mut()
            .filter(|two| two.request_id == request_id)
        {
            two.forking = false;
            two.error = Some(message);
        }
        cx.notify();
    }

    /// The fork's first message, sent from the fork's own composer (the
    /// shell's side chat pane), as if typed there.
    pub(crate) fn send_question_fork_prompt(&mut self, prompt: String, cx: &mut Context<Self>) {
        self.send(prompt, false, cx);
    }

    /// The panel's lines under the question while armed: what to do, where
    /// the fork works, why it didn't start.
    pub(super) fn render_two_ways_hint(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let two = self.two_ways()?.clone();
        let line = |text: String| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(px(16.0))
                .text_color(theme.text_faint)
                .child(SharedString::from(text))
        };
        // A clean checkout needs no choice, unless a fork into a new
        // worktree just failed.
        let offered = two.checkout != Checkout::Clean || two.error.is_some() || two.same_checkout;
        let checkout = offered.then(|| {
            let (note, action) = match (two.checkout, two.same_checkout) {
                (Checkout::NotGit, _) => (NOT_GIT_NOTE, None),
                (_, true) => (SAME_CHECKOUT_NOTE, Some((USE_WORKTREE, false))),
                (Checkout::Dirty, false) => (WORKTREE_NOTE, Some((USE_SAME_CHECKOUT, true))),
                (_, false) => (UNKNOWN_CHECKOUT_NOTE, Some((USE_SAME_CHECKOUT, true))),
            };
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(line(note.into()))
                .children(action.map(|(action, same)| {
                    div()
                        .id("question-fork-checkout")
                        .debug_selector(|| "question-fork-checkout".into())
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.accent)
                        .cursor_pointer()
                        .hover(|style| style.opacity(0.8))
                        .child(SharedString::from(action))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.set_same_checkout(same, cx)),
                        )
                }))
        });
        Some(
            div()
                .mt(px(4.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(line(HINT.into()))
                .children(checkout)
                .children(two.error.map(|error| {
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.danger)
                        .child(SharedString::from(error))
                }))
                .into_any_element(),
        )
    }

    /// The footer's left control: "Answer two ways", or "Answer one way"
    /// while armed. `None` where it isn't offered.
    pub(super) fn render_two_ways_toggle(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.question_fork_offered(cx) {
            return None;
        }
        let armed = self.two_ways().is_some();
        Some(
            crate::popover::btn_ghost(
                theme,
                if armed { TOGGLE_OFF } else { TOGGLE_ON },
                "question-fork-toggle",
            )
            .id("question-fork-toggle")
            .debug_selector(|| "question-fork-toggle".into())
            .flex()
            .items_center()
            .gap(px(6.0))
            .tooltip(crate::settings::widgets::text_tooltip(TOGGLE_TOOLTIP))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_two_ways(cx)))
            .into_any_element(),
        )
    }
}

#[cfg(feature = "question-panel-fixture")]
impl Composer {
    /// Fixture hook: the panel in a session, with `arm` armed to answer two
    /// ways, `first` picked for the session and `second` for the fork;
    /// `dirty` as the shell would say for a checkout with uncommitted changes.
    pub fn fixture_two_ways(
        &mut self,
        arm: bool,
        first: Option<usize>,
        second: Option<usize>,
        dirty: bool,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, _| {
            state.chats = vec![
                serde_json::from_value(serde_json::json!({
                    "id": "fixture-session", "deviceId": "fixture-host", "title": "Storage",
                    "archived": false, "createdAt": chrono::Utc::now(), "cwd": "/repo",
                    "config": { "harness": "claude-code", "sandbox": "workspace-write" },
                }))
                .expect("fixture session"),
            ];
            state.devices = vec![
                serde_json::from_value(serde_json::json!({
                    "id": "fixture-host", "name": "Studio", "platform": "linux",
                    "capabilities": [capabilities::QUESTION_FORK_V1],
                }))
                .expect("fixture host"),
            ];
            state.selected_chat = Some("fixture-session".into())
        });
        if !arm {
            return;
        }
        self.toggle_two_ways(cx);
        if let Some(first) = first {
            self.wizard_select(first, cx);
        }
        if let Some(second) = second {
            self.pick_second(second, cx);
        }
        if let Some(request_id) = self.two_ways().map(|two| two.request_id.clone()) {
            let checkout = if dirty { Checkout::Dirty } else { Checkout::Clean };
            self.set_question_fork_checkout(&request_id, checkout, cx);
        }
    }
}

/// An option row's "Fork" button while armed: outlined, filled once it is
/// the fork's answer.
pub(super) fn fork_pick(
    ix: usize,
    two: Option<&TwoWays>,
    session_pick: bool,
    theme: &Theme,
    cx: &Context<Composer>,
) -> Option<AnyElement> {
    let two = two?;
    let on = two.second == Some(ix);
    let accent = theme.accent;
    Some(
        div()
            .id(("question-fork-pick", ix))
            .debug_selector(move || format!("question-fork-pick-{ix}"))
            .flex_none()
            .h(px(22.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(if on {
                accent.opacity(0.0)
            } else {
                crate::theme::hairline(0.14)
            })
            .bg(if on {
                accent.opacity(0.18)
            } else {
                gpui::transparent_black()
            })
            .when(session_pick, |el| el.opacity(0.35))
            .when(!session_pick, |el| {
                el.cursor_pointer()
                    .hover(move |style| style.bg(accent.opacity(if on { 0.26 } else { 0.10 })))
            })
            .tooltip(crate::settings::widgets::text_tooltip(FORK_PICK_TOOLTIP))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.pick_second(ix, cx);
            }))
            .child(icon(icons::FORK).size(px(12.0)).text_color(if on {
                accent
            } else {
                theme.text_muted
            }))
            .child(
                div()
                    .text_size(crate::typography::ui_rems(11.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if on { accent } else { theme.text_muted })
                    .child(SharedString::from(FORK_PICK)),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_doc::MessageStatus;

    fn question() -> UserInputQuestion {
        UserInputQuestion {
            id: "q1".into(),
            header: "Storage".into(),
            question: "Which database should I use?".into(),
            options: vec!["Postgres".into(), "SQLite".into(), "Files".into()],
            multi_select: false,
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
            device_id: "d".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn text(id: &str, role: MessageRole) -> SessionMessageEntry {
        entry(
            id,
            role,
            vec![MessagePart::Text {
                id: format!("{id}:t"),
                text: id.into(),
            }],
        )
    }

    #[test]
    fn the_fork_is_cut_at_the_user_message_of_the_turn_that_asked() {
        let asked = entry(
            "a2",
            MessageRole::Assistant,
            vec![MessagePart::Input {
                id: "in-r1".into(),
                request_id: "r1".into(),
                questions: vec![question()],
                resolved: false,
            }],
        );
        let transcript = vec![
            text("u1", MessageRole::User),
            text("a1", MessageRole::Assistant),
            text("u2", MessageRole::User),
            asked,
            // A steer typed while the agent waits comes after the question.
            text("u3", MessageRole::User),
        ];
        assert_eq!(anchor(&transcript, "r1").as_deref(), Some("u2"));
        assert_eq!(anchor(&transcript, "gone"), None);
    }

    #[test]
    fn both_ways_need_two_different_answers() {
        let mut wizard = Wizard::new("r1".into(), vec![question()]);
        let mut two = TwoWays {
            request_id: "r1".into(),
            ..TwoWays::default()
        };
        assert_eq!(choice(&wizard, &two), None, "nothing picked");
        two.second = Some(1);
        assert_eq!(choice(&wizard, &two), None, "no answer for the session");
        assert_eq!(armed_step(wizard.select(0)), WizardStep::Stay);
        let (answers, second) = choice(&wizard, &two).unwrap();
        assert_eq!(answers[0].labels, vec!["Postgres".to_string()]);
        assert_eq!(second, "SQLite");
        // A typed answer stands for the session's, unless it is the fork's.
        wizard.set_typed("SQLite".into());
        assert_eq!(choice(&wizard, &two), None);
        wizard.set_typed("A JSON file".into());
        assert_eq!(
            choice(&wizard, &two).unwrap().0[0].labels,
            vec!["A JSON file".to_string()]
        );
    }
}
