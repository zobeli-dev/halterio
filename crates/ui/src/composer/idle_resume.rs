//! IM1 in the composer: the card that asks before a send resumes a large,
//! long-idle Claude session, and what each of its choices does
//! ([`crate::idle_resume`] holds the decision and the wording).
//!
//! One line over the composer: how long the session sat and how big it is
//! (the why on hover), the two choices the keys answer, a "⋯" menu with the
//! rest, and × (or Esc) to cancel. The draft stays in the composer until the
//! user chooses:
//! - **Send anyway** sends it as typed, with the full context.
//! - **Compact & send** sends Claude Code's own `/compact` to the
//!   session and takes the draft out of the composer: it shows as queued in
//!   the card while the composer takes a new draft (which can't be sent
//!   until the queued one is out, so they go in order). Once the session's
//!   measured context has shrunk, the queued message sends. If it didn't
//!   shrink, or the user cancels, it goes back into the composer, ahead of
//!   anything typed meanwhile (DAN-112).
//! - **New session from a summary** (in "⋯") asks the host for a session of
//!   its own on the same checkout that starts from a handoff brief
//!   (`ForkChatAt { fromSummary }`), moves the draft there and sends it.
//! - **Cancel** keeps the draft.
//!
//! "Don't ask again" sits in "⋯" too, and applies with whichever choice
//! follows.

use gpui::{
    AnyElement, Context, FontWeight, SharedString, Subscription, Task, div, prelude::*, px,
};
use halterio_doc::SessionCommandPayload;
use halterio_proto::workspace::capabilities;
use halterio_proto::{RunRequest, SandboxLevel};
use halterio_rpc::methods;

use super::{Composer, QUEUE_COMPOSER_OVERLAP};
use crate::attachments::StagedAttachment;
use crate::icons::{self, icon};
use crate::idle_resume::{self as ir, Ask, Choice, CompactProgress};
use crate::popover;
use crate::theme::Theme;

const SIDE_INSET: f32 = 16.0;
/// The card's one row, as tall as its progress line.
const ROW_HEIGHT: f32 = 36.0;
/// Below this composer width the choices drop their key hints.
const KEY_HINTS_MIN_WIDTH: f32 = 560.0;

/// Where the card stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) enum Phase {
    #[default]
    Idle,
    /// The card is up for `chat_id`'s draft.
    Asking {
        chat_id: String,
        ask: Ask,
        dont_ask_again: bool,
        /// The chat's host can start a session from a summary, and there's
        /// a message to cut at.
        summary: Option<String>,
    },
    /// `/compact` went to `chat_id` as `message_id`; the draft waits.
    Compacting {
        chat_id: String,
        message_id: String,
        tokens_before: u64,
        seen_running: bool,
        /// Since when the turn has looked over without a smaller context:
        /// failed only once [`ir::LATE_MEASUREMENT_GRACE`] has passed.
        doubt_since: Option<std::time::Instant>,
    },
    /// The host is making the new session.
    Forking {
        source_chat_id: String,
        chat_id: String,
    },
    /// The new session exists; the draft sends once it's listed and open.
    Opening { chat_id: String },
}

impl Phase {
    /// The chat whose composer the card belongs to.
    fn chat(&self) -> Option<&str> {
        match self {
            Self::Idle => None,
            Self::Asking { chat_id, .. }
            | Self::Compacting { chat_id, .. }
            | Self::Opening { chat_id } => Some(chat_id),
            Self::Forking { source_chat_id, .. } => Some(source_chat_id),
        }
    }

    fn busy(&self) -> bool {
        matches!(
            self,
            Self::Compacting { .. } | Self::Forking { .. } | Self::Opening { .. }
        )
    }
}

/// A draft taken out of a composer: what a send would carry.
#[derive(Default)]
pub(super) struct Draft {
    pub(super) text: String,
    attachments: Vec<StagedAttachment>,
    debug: bool,
    goal: bool,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.is_empty() && self.attachments.is_empty() && !self.debug && !self.goal
    }
}

/// The message Compact & send queued: out of the composer until it sends,
/// or comes back on Cancel or a failure.
pub(crate) struct Held {
    pub(crate) chat_id: String,
    pub(super) draft: Draft,
}

/// The composer's IM1 state.
#[derive(Default)]
pub(crate) struct IdleResume {
    pub(crate) phase: Phase,
    /// The message Compact & send holds while the session compacts.
    pub(crate) held: Option<Held>,
    /// The next submit is the user's answer: it doesn't ask again.
    bypass_once: bool,
    /// Follows the session while a choice is under way.
    watch: Option<Subscription>,
    /// The deadline of the step under way.
    timer: Option<Task<()>>,
    /// A compaction that looks failed, checked once more.
    grace: Option<Task<()>>,
    /// The card's "⋯" menu: the summary session and "Don't ask again".
    pub(crate) more: popover::Popup<()>,
}

impl Composer {
    /// The hook in `submit`: `true` when this send stopped to ask.
    pub(super) fn idle_resume_asks(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if std::mem::take(&mut self.idle_resume.bypass_once) {
            return false;
        }
        let state = self.state.read(cx);
        let Some(chat) = state.selected_chat_row() else {
            return false;
        };
        let facts = ir::ResumeFacts {
            sender: ir::Sender::DesktopComposer,
            setting_on: crate::settings::ask_before_idle_resume(cx),
            session_harness: chat.config.as_ref().map(|config| config.harness),
            send_harness: self.pickers.read(cx).resolved(cx).harness,
            context_tokens: state.context_usage.and_then(|usage| usage.tokens),
            last_activity_ms: ir::last_model_activity_ms(&state.transcript)
                .or_else(|| chat.last_message_at.map(|at| at.timestamp_millis())),
            now_ms: chrono::Utc::now().timestamp_millis(),
            native_command: text.trim_start().starts_with('/'),
            host_starts_fresh: is_hive_lead(state, &chat.id)
                && state.chat_host_supports(&chat.id, capabilities::HIVE_FRESH_SESSION_V1),
        };
        let Some(ask) = ir::should_ask(&facts) else {
            return false;
        };
        let summary = state
            .chat_host_supports(&chat.id, capabilities::FORK_FROM_SUMMARY_V1)
            .then(|| ir::last_user_message(&state.transcript).map(str::to_owned))
            .flatten();
        self.idle_resume.phase = Phase::Asking {
            chat_id: chat.id.clone(),
            ask,
            dont_ask_again: false,
            summary,
        };
        cx.notify();
        true
    }

    /// The hook in `send_blocked`: this chat's draft is held by a choice
    /// under way.
    pub(super) fn idle_resume_holds_send(&self) -> bool {
        self.idle_resume.phase.busy()
            && self.idle_resume.phase.chat() == Some(self.current_key.as_str())
    }

    /// Back to no card. A held message goes back into its composer.
    fn idle_resume_reset(&mut self, cx: &mut Context<Self>) {
        if let Some(held) = self.idle_resume.held.take() {
            self.put_draft(&held.chat_id, held.draft, cx);
        }
        self.idle_resume.more = popover::Popup::default();
        self.idle_resume.phase = Phase::Idle;
        self.idle_resume.watch = None;
        self.idle_resume.timer = None;
        self.idle_resume.grace = None;
        cx.notify();
    }

    fn idle_resume_fail(&mut self, chat_id: String, message: String, cx: &mut Context<Self>) {
        self.idle_resume_reset(cx);
        self.failure = Some(message.into());
        self.failure_key = Some(chat_id);
        cx.notify();
    }

    /// Follow the session (and stop at `deadline`) while a choice is under way.
    fn idle_resume_follow(
        &mut self,
        deadline: std::time::Duration,
        timeout_message: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.idle_resume.watch = Some(cx.observe(&self.state, |this, _, cx| {
            this.idle_resume_check(cx);
        }));
        let started = self.idle_resume.phase.clone();
        self.idle_resume.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(deadline).await;
            this.update(cx, |this, cx| {
                if this.idle_resume.phase == started
                    || matches!(
                        (&this.idle_resume.phase, &started),
                        (Phase::Compacting { message_id: a, .. }, Phase::Compacting { message_id: b, .. }) if a == b
                    )
                {
                    let chat = this.idle_resume.phase.chat().unwrap_or_default().to_owned();
                    this.idle_resume_fail(chat, timeout_message.to_owned(), cx);
                }
            })
            .ok();
        }));
    }

    /// The user's answer.
    pub(crate) fn idle_resume_choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let Phase::Asking {
            chat_id,
            ask,
            dont_ask_again,
            summary,
        } = std::mem::take(&mut self.idle_resume.phase)
        else {
            return;
        };
        self.idle_resume.more = popover::Popup::default();
        let outcome = ir::outcome(choice, dont_ask_again);
        if outcome.turn_setting_off {
            crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |settings| {
                settings.ask_before_idle_resume = false;
            });
        }
        // The answer belongs to the session it was asked for.
        if self.current_key != chat_id {
            self.idle_resume_reset(cx);
            return;
        }
        match outcome.choice {
            Choice::Cancel => self.idle_resume_reset(cx),
            Choice::ContinueFullContext => {
                self.idle_resume_reset(cx);
                self.idle_resume_send(cx);
            }
            Choice::CompactThenSend => self.idle_resume_compact(chat_id, ask, cx),
            Choice::NewSessionFromSummary => match summary {
                Some(message_id) => self.idle_resume_summary(chat_id, message_id, cx),
                None => self.idle_resume_reset(cx),
            },
        }
    }

    /// Send Claude Code's own `/compact` to the session; the draft waits.
    fn idle_resume_compact(&mut self, chat_id: String, ask: Ask, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (Some(engine), Some(chat)) = (state.engine().cloned(), state.selected_chat_row())
        else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx)).to_owned();
            self.idle_resume_fail(chat_id, message, cx);
            return;
        };
        let cwd = chat.cwd.clone().unwrap_or_else(|| ".".into());
        let resolved = self.pickers.read(cx).resolved(cx);
        let message_id = uuid::Uuid::new_v4().to_string();
        let command = SessionCommandPayload::Run {
            request: RunRequest {
                account: resolved.account.clone(),
                mcp: None,
                prompt: "/compact".into(),
                harness: resolved.harness,
                model: resolved.model.clone(),
                reasoning: resolved.reasoning,
                model_options: resolved.model_options.clone(),
                cwd,
                sandbox: SandboxLevel::WorkspaceWrite,
                auto_approve: false,
                resume: None,
                attachments: Vec::new(),
                worktree: None,
                env: Default::default(),
            },
            message_id: message_id.clone(),
        };
        let params = serde_json::json!({ "chatId": chat_id, "command": command });
        // Queued: out of the composer, which is free for the next draft.
        let draft = self.take_draft(cx);
        self.idle_resume.held = Some(Held {
            chat_id: chat_id.clone(),
            draft,
        });
        self.idle_resume.phase = Phase::Compacting {
            chat_id: chat_id.clone(),
            message_id,
            tokens_before: ask.context_tokens,
            seen_running: false,
            doubt_since: None,
        };
        self.idle_resume_follow(ir::COMPACT_DEADLINE, ir::COMPACT_TIMED_OUT, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let sent = engine.client().call(methods::QUEUE_COMMAND, params).await;
            this.update(cx, |this, cx| match sent {
                Ok(_) => this.idle_resume_check(cx),
                Err(error) => this.idle_resume_fail(
                    chat_id,
                    crate::user_error::rpc("compact the session", &error),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    /// Ask the host for a new session from a summary of this one.
    fn idle_resume_summary(&mut self, source: String, message_id: String, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (Some(engine), Some(chat)) = (state.engine().cloned(), state.selected_chat_row())
        else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx)).to_owned();
            self.idle_resume_fail(source, message, cx);
            return;
        };
        let new_chat = uuid::Uuid::new_v4().to_string();
        let params = serde_json::json!({
            "chatId": new_chat,
            "sourceChatId": source,
            "messageId": message_id,
            "fromSummary": true,
            "targetDeviceId": chat.device_id,
        });
        self.idle_resume.phase = Phase::Forking {
            source_chat_id: source.clone(),
            chat_id: new_chat.clone(),
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let made = engine
                .client()
                .call_as::<halterio_proto::Chat>(methods::FORK_CHAT_AT, params)
                .await;
            this.update(cx, |this, cx| match made {
                Ok(chat) => this.idle_resume_open(source, chat, cx),
                Err(error) => this.idle_resume_fail(
                    source,
                    crate::user_error::rpc("start a new session", &error),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    /// The new session exists: move the draft there and open it. The draft
    /// sends from [`Self::idle_resume_check`] once the session is listed.
    fn idle_resume_open(
        &mut self,
        source: String,
        chat: halterio_proto::Chat,
        cx: &mut Context<Self>,
    ) {
        if !matches!(&self.idle_resume.phase, Phase::Forking { chat_id, .. } if *chat_id == chat.id)
        {
            return; // Cancelled meanwhile: the new session stays, unsent to.
        }
        if self.current_key != source {
            // The user moved on: the draft stays where it was typed.
            self.idle_resume_reset(cx);
            return;
        }
        self.move_draft(&source, &chat.id, cx);
        self.idle_resume.phase = Phase::Opening {
            chat_id: chat.id.clone(),
        };
        self.idle_resume_follow(
            ir::NEW_SESSION_DEADLINE,
            "The new session didn\u{2019}t open in time. Your message is in its composer.",
            cx,
        );
        let id = chat.id.clone();
        self.state
            .update(cx, |state, cx| state.select_sent_chat(id, cx));
        cx.notify();
    }

    /// Move `from`'s draft (text, attachments, window captures) to `to`.
    pub(super) fn move_draft(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_string();
        if !text.is_empty() {
            self.drafts.insert(to.to_owned(), text);
        }
        self.drafts.remove(from);
        self.input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        if let Some(staged) = self.attachments.remove(from) {
            self.attachments.insert(to.to_owned(), staged);
        }
        if let Some(draft) = self.attachment_drafts.remove(from) {
            self.attachment_drafts.insert(to.to_owned(), draft);
        }
        // Debug mode belongs to the draft.
        if self.debug_mode.remove(from) {
            self.debug_mode.insert(to.to_owned());
        }
        if self.goal_mode.remove(from) {
            self.goal_mode.insert(to.to_owned());
        }
    }

    /// Take the open chat's draft (text, attachments, debug and goal mode) out
    /// of the composer. Its chip numbering stays, so chips typed next don't
    /// reuse the taken draft's numbers.
    pub(super) fn take_draft(&mut self, cx: &mut Context<Self>) -> Draft {
        let key = self.current_key.clone();
        let text = self.input.read(cx).text().to_string();
        if !text.is_empty() {
            self.input
                .update(cx, |input, cx| input.set_text(String::new(), cx));
        }
        self.drafts.remove(&key);
        Draft {
            text,
            attachments: self.attachments.remove(&key).unwrap_or_default(),
            debug: self.debug_mode.remove(&key),
            goal: self.goal_mode.remove(&key),
        }
    }

    /// Put `draft` back into `key`'s composer, ahead of what's there now.
    pub(super) fn put_draft(&mut self, key: &str, draft: Draft, cx: &mut Context<Self>) {
        if draft.is_empty() {
            return;
        }
        let open = key == self.current_key;
        let newer = if open {
            self.input.read(cx).text().to_string()
        } else {
            self.drafts.get(key).cloned().unwrap_or_default()
        };
        let text = [draft.text, newer]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        if open {
            self.input.update(cx, |input, cx| input.set_text(text, cx));
        } else if !text.is_empty() {
            self.drafts.insert(key.to_owned(), text);
        }
        if !draft.attachments.is_empty() {
            let staged = self.attachments.entry(key.to_owned()).or_default();
            let newer = std::mem::replace(staged, draft.attachments);
            staged.extend(newer);
        }
        if draft.debug {
            self.debug_mode.insert(key.to_owned());
        }
        if draft.goal {
            self.goal_mode.insert(key.to_owned());
        }
        if !open {
            self.sync_unsent_drafts(cx);
        }
        cx.notify();
    }

    /// Send the held message the ordinary way. A draft typed meanwhile steps
    /// aside for it and comes back after.
    fn idle_resume_send_held(&mut self, held: Held, cx: &mut Context<Self>) {
        let typed = self.take_draft(cx);
        // The send restarts chip numbering; the draft coming back keeps its.
        let numbering = self.attachment_drafts.remove(&self.current_key);
        self.put_draft(&held.chat_id, held.draft, cx);
        self.idle_resume_send(cx);
        let key = self.current_key.clone();
        if let Some(numbering) = numbering {
            self.attachment_drafts.insert(key.clone(), numbering);
        }
        self.put_draft(&key, typed, cx);
    }

    /// The session changed while a choice is under way.
    fn idle_resume_check(&mut self, cx: &mut Context<Self>) {
        match self.idle_resume.phase.clone() {
            Phase::Compacting {
                chat_id,
                message_id,
                tokens_before,
                seen_running,
                doubt_since,
            } => {
                // Its progress is only readable while it's open; a held
                // draft sends once the user is back on it.
                if self.current_key != chat_id {
                    return;
                }
                let live = self.run_live(cx);
                let seen_running = seen_running || live;
                if let Phase::Compacting {
                    seen_running: seen, ..
                } = &mut self.idle_resume.phase
                {
                    *seen = seen_running;
                }
                let state = self.state.read(cx);
                let progress = ir::compact_progress(
                    &state.transcript,
                    &message_id,
                    live,
                    seen_running,
                    tokens_before,
                    state.context_usage.and_then(|usage| usage.tokens),
                );
                match progress {
                    CompactProgress::Running => {}
                    CompactProgress::Compacted => {
                        let held = self.idle_resume.held.take();
                        self.idle_resume_reset(cx);
                        match held {
                            Some(held) => self.idle_resume_send_held(held, cx),
                            None => self.idle_resume_send(cx),
                        }
                    }
                    CompactProgress::Failed => {
                        let now = cx.background_executor().now();
                        match doubt_since {
                            Some(since)
                                if now.duration_since(since) >= ir::LATE_MEASUREMENT_GRACE =>
                            {
                                self.idle_resume_fail(chat_id, ir::COMPACT_FAILED.to_owned(), cx);
                            }
                            Some(_) => {}
                            None => {
                                if let Phase::Compacting { doubt_since, .. } =
                                    &mut self.idle_resume.phase
                                {
                                    *doubt_since = Some(now);
                                }
                                self.idle_resume.grace = Some(cx.spawn(async move |this, cx| {
                                    cx.background_executor()
                                        .timer(ir::LATE_MEASUREMENT_GRACE)
                                        .await;
                                    this.update(cx, |this, cx| this.idle_resume_check(cx)).ok();
                                }));
                            }
                        }
                    }
                }
            }
            Phase::Opening { chat_id } => {
                let state = self.state.read(cx);
                if state.selected_chat.as_deref() != Some(chat_id.as_str()) {
                    // The user went elsewhere: the draft waits in the new session.
                    self.idle_resume_reset(cx);
                    return;
                }
                let listed = state.chats.iter().any(|chat| chat.id == chat_id);
                if listed && self.current_key == chat_id {
                    self.idle_resume_reset(cx);
                    self.idle_resume_send(cx);
                }
            }
            Phase::Idle | Phase::Asking { .. } | Phase::Forking { .. } => {}
        }
    }

    /// Send the draft the ordinary way, without asking again.
    fn idle_resume_send(&mut self, cx: &mut Context<Self>) {
        self.idle_resume.bypass_once = true;
        self.submit(false, cx);
        // Not consumed when the submit stopped before the question.
        self.idle_resume.bypass_once = false;
    }

    /// Enter or the send chord while the card asks for this chat's draft:
    /// `true` when the key answered it with `choice`.
    pub(super) fn idle_resume_answer_key(
        &mut self,
        choice: Choice,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.idle_resume_asking_here() {
            return false;
        }
        self.idle_resume_choose(choice, cx);
        true
    }

    fn idle_resume_asking_here(&self) -> bool {
        matches!(self.idle_resume.phase, Phase::Asking { .. })
            && self.idle_resume.phase.chat() == Some(self.current_key.as_str())
    }

    /// Esc while the card asks for this chat's draft: closes "⋯" if it's
    /// open, else cancels (the draft stays). `true` when it did either.
    pub(super) fn idle_resume_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.idle_resume_asking_here() {
            return false;
        }
        if self.idle_resume.more.is_open() {
            self.idle_resume_close_more(cx);
        } else {
            self.idle_resume_choose(Choice::Cancel, cx);
        }
        true
    }

    fn idle_resume_toggle_more(&mut self, cx: &mut Context<Self>) {
        if self.idle_resume.more.take_press_was_open() || self.idle_resume.more.is_open() {
            self.idle_resume_close_more(cx);
        } else {
            self.idle_resume.more.open(());
            cx.notify();
        }
    }

    fn idle_resume_close_more(&mut self, cx: &mut Context<Self>) {
        if self.idle_resume.more.begin_close() {
            popover::reap_popup(cx, |this: &mut Self| &mut this.idle_resume.more);
        }
        cx.notify();
    }

    fn idle_resume_toggle_dont_ask(&mut self, cx: &mut Context<Self>) {
        if let Phase::Asking { dont_ask_again, .. } = &mut self.idle_resume.phase {
            *dont_ask_again = !*dont_ask_again;
            cx.notify();
        }
    }

    /// The card over the composer, for this chat's draft.
    pub(super) fn render_idle_resume(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Under the ⌘Enter send setting Enter adds a line; while the card
        // asks it answers instead. No notify: the input looks the same.
        let asking = self.idle_resume_asking_here();
        if self.input.read(cx).enter_answers_card != asking {
            self.input
                .update(cx, |input, _| input.enter_answers_card = asking);
        }
        let phase = &self.idle_resume.phase;
        if phase.chat() != Some(self.current_key.as_str()) {
            return None;
        }
        let theme = Theme::of(cx).clone();
        let body = match phase.clone() {
            Phase::Idle => return None,
            Phase::Asking {
                ask,
                dont_ask_again,
                summary,
                ..
            } => {
                self.render_idle_resume_question(ask, dont_ask_again, summary.is_some(), &theme, cx)
            }
            Phase::Compacting { .. } => div()
                .flex()
                .flex_col()
                .children(self.render_idle_resume_held(&theme))
                .child(self.render_idle_resume_progress(
                    ir::COMPACTING,
                    ir::COMPACTING_DETAIL,
                    &theme,
                    cx,
                ))
                .into_any_element(),
            Phase::Forking { .. } | Phase::Opening { .. } => self.render_idle_resume_progress(
                ir::STARTING_SUMMARY,
                ir::STARTING_SUMMARY_DETAIL,
                &theme,
                cx,
            ),
        };
        let surface = crate::queue::queue_panel_surface(&theme, cx.has_active_drag()).child(body);
        Some(
            div()
                .mx(px(SIDE_INSET))
                // Cancel the column gap and tuck behind the composer.
                .mb(px(-(Theme::SPACE_SM + QUEUE_COMPOSER_OVERLAP)))
                .child(crate::frost::frosted(
                    crate::queue::PANEL_RADIUS,
                    crate::frost::MENU_BLUR,
                    surface,
                ))
                .into_any_element(),
        )
    }

    fn choice_button(
        &self,
        choice: Choice,
        primary: bool,
        key_hints: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = theme.accent;
        let hint = choice
            .key_hint(cfg!(target_os = "macos"))
            .filter(|_| key_hints);
        let button = popover::btn_ghost(theme, choice.label(), choice.selector())
            .id(choice.selector())
            .debug_selector(move || choice.selector().into())
            .role(gpui::Role::Button)
            .tab_index(0)
            .focus_visible(move |style| style.bg(accent.opacity(0.14)))
            .flex_none()
            .whitespace_nowrap()
            .px(px(10.0))
            .py(px(4.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .when_some(hint, |el, hint| el.child(popover::kbd_hint(theme, hint)));
        // Outlined, not filled: the composer's frost sits right below.
        let button = if primary {
            button
                .border_1()
                .border_color(theme.border_strong)
                .text_color(theme.text)
        } else {
            button
        };
        button
            .on_click(cx.listener(move |this, _, _, cx| this.idle_resume_choose(choice, cx)))
            .into_any_element()
    }

    /// A 26px square button with one glyph: "⋯" and ×.
    fn card_icon_button(
        &self,
        id: &'static str,
        glyph: &'static str,
        label: &'static str,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let accent = theme.accent;
        div()
            .id(id)
            .debug_selector(move || id.into())
            .role(gpui::Role::Button)
            .aria_label(label)
            .tab_index(0)
            .focus_visible(move |style| style.bg(accent.opacity(0.14)))
            .relative()
            .flex_none()
            .size(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|style| style.bg(crate::theme::ink(0.06)))
            .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
    }

    fn render_idle_resume_question(
        &self,
        ask: Ask,
        dont_ask_again: bool,
        summary: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // A narrow composer drops the key hints before the choices squeeze.
        let key_hints = self
            .last_available_width
            .unwrap_or(super::COMPOSER_MAX_WIDTH)
            >= KEY_HINTS_MIN_WIDTH;
        let headline = SharedString::from(ir::headline(ask));
        let detail = SharedString::from(ir::detail(ask));
        // The why, on hover: the line says what was measured, not the cost.
        let text = div()
            .id("idle-resume-why")
            .debug_selector(|| "idle-resume-why".into())
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(crate::typography::ui_rems(13.0))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(headline.clone()),
            )
            .child(
                icon(icons::INFO_CIRCLE)
                    .flex_none()
                    .size(px(12.0))
                    .text_color(theme.text_faint),
            )
            .tooltip(crate::settings::widgets::text_tooltip_above(detail.clone()));
        let more_open = self.idle_resume.more.get().is_some();
        let menu = more_open.then(|| {
            popover::anchored_menu_above_end(
                "idle-resume-more-menu",
                self.render_idle_resume_more(dont_ask_again, summary, theme, cx),
                self.idle_resume.more.closing_since(),
            )
        });
        let more = self
            .card_icon_button(
                "idle-resume-more",
                icons::MORE_HORIZONTAL,
                "More choices",
                theme,
            )
            .aria_expanded(more_open)
            .when(more_open, |el| el.bg(crate::theme::ink(0.06)))
            .when(!more_open, |el| {
                el.tooltip(crate::settings::widgets::text_tooltip_above("More choices"))
            })
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.idle_resume.more.note_trigger_press()),
            )
            .on_click(cx.listener(|this, _, _, cx| this.idle_resume_toggle_more(cx)))
            .children(menu);
        let cancel = self
            .card_icon_button(
                Choice::Cancel.selector(),
                icons::QUEUE_CLOSE,
                "Cancel",
                theme,
            )
            .tooltip(crate::settings::widgets::text_tooltip_above(
                "Cancel \u{00b7} Esc",
            ))
            .on_click(cx.listener(|this, _, _, cx| this.idle_resume_choose(Choice::Cancel, cx)));
        div()
            .id("idle-resume-card")
            .debug_selector(|| "idle-resume-card".into())
            .role(gpui::Role::Group)
            .aria_label(SharedString::from(format!("{headline}. {detail}")))
            .min_h(px(ROW_HEIGHT))
            .pl(px(8.0))
            .pr(px(2.0))
            .mb(px(4.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                icon(icons::CLOCK_CIRCLE)
                    .flex_none()
                    .size(px(14.0))
                    .text_color(theme.warning_muted),
            )
            .child(text)
            .child(self.choice_button(Choice::ContinueFullContext, false, key_hints, theme, cx))
            .child(self.choice_button(Choice::CompactThenSend, true, key_hints, theme, cx))
            .child(more)
            .child(cancel)
            .into_any_element()
    }

    /// "⋯": the summary session (when the host makes one) and the box.
    fn render_idle_resume_more(
        &self,
        dont_ask_again: bool,
        summary: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut card = popover::popover_card(theme)
            .w(px(250.0))
            .debug_selector(|| "idle-resume-more-menu".into())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.idle_resume_close_more(cx)));
        if summary {
            let choice = Choice::NewSessionFromSummary;
            card = card.child(
                popover::menu_row(theme, false, choice.selector())
                    .id(choice.selector())
                    .debug_selector(move || choice.selector().into())
                    .role(gpui::Role::MenuItem)
                    .child(
                        icon(icons::FORK)
                            .flex_none()
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    )
                    .child(div().flex_1().child(choice.label()))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.idle_resume_choose(choice, cx)),
                    ),
            );
        }
        // Ticking keeps the menu up: the box applies with the choice that
        // follows, so the user still picks one.
        let dont_ask = popover::menu_row(theme, false, "idle-resume-dont-ask")
            .id("idle-resume-dont-ask")
            .debug_selector(|| "idle-resume-dont-ask".into())
            .role(gpui::Role::MenuItemCheckBox)
            .aria_label("Don\u{2019}t ask again")
            .aria_toggled(if dont_ask_again {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .child(
                div()
                    .w(px(16.0))
                    .flex()
                    .justify_center()
                    .child(checkbox(theme, dont_ask_again)),
            )
            .child(div().flex_1().child("Don\u{2019}t ask again"))
            .on_click(cx.listener(|this, _, _, cx| this.idle_resume_toggle_dont_ask(cx)));
        card.child(dont_ask).into_any_element()
    }

    /// The held message, as a row of the message queue would show it.
    fn render_idle_resume_held(&self, theme: &Theme) -> Option<AnyElement> {
        use crate::queue::{PANEL_PAD_X, QUEUE_ICON_SIZE, QUEUE_TEXT_SIZE, ROW_PAD_X};
        let held = self
            .idle_resume
            .held
            .as_ref()
            .filter(|held| held.chat_id == self.current_key)?;
        let text = super::paste_card::expand(&held.draft.text).into_owned();
        let (text, chips) = crate::queue::queue_row_text(&text, &[]);
        let files = held.draft.attachments.len();
        let line_height = if chips.is_empty() { 16.0 } else { 20.0 };
        Some(
            div()
                .debug_selector(|| "idle-resume-held".into())
                .h(px(crate::queue::ROW_HEIGHT))
                .flex_none()
                .px(px(ROW_PAD_X - PANEL_PAD_X))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div().w(px(14.0)).flex_none().flex().justify_center().child(
                        icon(icons::QUEUE_DRAG_HANDLE)
                            .size(px(QUEUE_ICON_SIZE))
                            .text_color(theme.text_muted.opacity(0.35)), // contrast-exempt: decorative drag handle
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(QUEUE_TEXT_SIZE))
                        .line_height(px(line_height))
                        .text_color(theme.text.opacity(0.9))
                        .child(super::chip_text(text, chips, theme)),
                )
                .when(files > 0, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .text_size(px(QUEUE_TEXT_SIZE))
                            .text_color(theme.text_muted)
                            .child(
                                icon(icons::QUEUE_PAPERCLIP)
                                    .size(px(QUEUE_ICON_SIZE))
                                    .text_color(theme.text_muted),
                            )
                            .child(files.to_string()),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_idle_resume_progress(
        &self,
        headline: &'static str,
        detail: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = theme.accent;
        let cancel = popover::btn_ghost(theme, "Cancel", "idle-resume-stop")
            .id("idle-resume-stop")
            .debug_selector(|| "idle-resume-stop".into())
            .role(gpui::Role::Button)
            .tab_index(0)
            .focus_visible(move |style| style.bg(accent.opacity(0.14)))
            .flex_none()
            .py(px(4.0))
            .on_click(cx.listener(|this, _, _, cx| this.idle_resume_reset(cx)));
        // The task list's working wings, in the theme's glyph tones.
        let spinner = crate::loaders::wing_spinner(
            "idle-resume-progress",
            2.5,
            theme.glyph,
            cx.entity_id(),
            cx,
        );
        div()
            .debug_selector(|| "idle-resume-progress".into())
            .min_h(px(ROW_HEIGHT))
            .pl(px(8.0))
            .pr(px(2.0))
            .mb(px(4.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_none().child(spinner))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(headline),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_muted)
                            .child(detail),
                    ),
            )
            .child(cancel)
            .into_any_element()
    }
}

/// A 14px checkbox in the theme's accent.
fn checkbox(theme: &Theme, on: bool) -> gpui::Div {
    div()
        .flex_none()
        .size(px(14.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .when(on, |el| el.bg(theme.accent))
        .when(!on, |el| {
            el.border_1().border_color(theme.text_muted.opacity(0.5))
        })
        .when(on, |el| {
            el.child(icon(icons::CHECK).size(px(10.0)).text_color(theme.on_solid))
        })
}

impl Composer {
    /// Fixture hook (`idle-resume-fixture`): type `draft` and send it, so the
    /// card asks; `step` `more` opens its "⋯" menu, `compacting` or `summary`
    /// shows that progress instead. Needs a selected chat whose facts ask.
    #[doc(hidden)]
    pub fn fixture_idle_resume(&mut self, draft: &str, step: &str, cx: &mut Context<Self>) {
        let draft = draft.to_owned();
        self.input.update(cx, |input, cx| input.set_text(draft, cx));
        self.submit(false, cx);
        let Phase::Asking { chat_id, ask, .. } = self.idle_resume.phase.clone() else {
            return;
        };
        if step == "more" {
            self.idle_resume.more.open(());
            cx.notify();
            return;
        }
        if step == "compacting" {
            let draft = self.take_draft(cx);
            self.idle_resume.held = Some(Held {
                chat_id: chat_id.clone(),
                draft,
            });
        }
        self.idle_resume.phase = match step {
            "compacting" => Phase::Compacting {
                chat_id,
                message_id: "fixture-compact".into(),
                tokens_before: ask.context_tokens,
                seen_running: true,
                doubt_since: None,
            },
            "summary" => Phase::Forking {
                source_chat_id: chat_id,
                chat_id: "fixture-new".into(),
            },
            _ => return,
        };
        cx.notify();
    }
}

/// Whether `chat_id` leads in the Hive: a bug's session, or one of a bug's
/// other conversations (H13).
fn is_hive_lead(state: &crate::state::AppState, chat_id: &str) -> bool {
    let preferences = &state.sidebar_preferences;
    halterio_proto::hive::bug(&preferences.hive, chat_id).is_some()
        || preferences
            .hive_threads
            .iter()
            .any(|thread| thread.session_id == chat_id)
}
