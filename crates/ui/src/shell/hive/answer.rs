//! Answering from the list (H10, docs/design/hive.md §6): a "Needs you" line
//! that ends with two or three answers in brackets
//! (`halterio_proto::hive::need_line`) shows them as buttons in the Overview.
//! A tap sends the bug an ordinary message from the person, quoting the line
//! and giving the answer ([`halterio_proto::hive::answer_message`]), through
//! the session's queue, so it waits for a turn that is running as a typed
//! message would. A line one of the bug's conversations listed (H13) is
//! answered in that conversation, never in the bug's own session.
//!
//! The answers are the lead's words: each button is clipped to one line, and
//! what a tap sends is that text and the line, nothing else.
//!
//! What this view sent is kept in memory ([`Answered`]): the chosen button
//! stays lit, the line says "Sent: …", and the line's buttons take no second
//! tap until the lead has had its turn with it. An answer held in the bug's
//! queue counts as on its way until its message is in the bug's transcript,
//! so the gap between two turns doesn't offer the buttons again.

use super::*;
use crate::settings::widgets;

/// What this view sent, by bug and line.
#[derive(Default)]
pub(super) struct Answered(HashMap<(String, String), Sent>);

struct Sent {
    choice: String,
    /// The session it went to: the bug's, or the conversation's that asked.
    to: String,
    /// The row's `needsAt` while the answer was still on its way (last seen
    /// before it reached the bug's transcript): a rewrite after it, once the
    /// bug's turn is over, means the lead had the answer and kept the line.
    needs_at: Option<DateTime<Utc>>,
    /// Where the answer is.
    at: Delivery,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Delivery {
    /// `QueueMessage` hasn't answered yet.
    Sending,
    /// Queued as this row, and not in the bug's transcript yet (the row's
    /// id becomes its message's id). It may wait behind other turns there,
    /// so neither the bug's status nor a rewrite of its list says anything
    /// about it yet.
    Queued(String),
    /// In the bug's transcript (or the host didn't say which row it is).
    Delivered,
}

/// A line's words as a key: case and spacing aside.
fn key(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The bug's own needs, as its row has them now.
fn row_needs<'a>(state: &'a AppState, bug: &str) -> Option<&'a halterio_proto::hive::HiveNeeds> {
    state
        .sidebar_preferences
        .hive_needs
        .iter()
        .find(|needs| needs.session_id == bug)
}

/// The session that listed `bug`'s line `text`, and so hears its answer: one
/// of its conversations (H13), else the bug's own.
pub(super) fn asked_by(state: &AppState, bug: &str, text: &str) -> String {
    let wanted = key(text);
    row_needs(state, bug)
        .and_then(|needs| {
            let ix = needs
                .items
                .iter()
                .position(|item| key(&halterio_proto::hive::need_line(item).text) == wanted)?;
            Some(halterio_proto::hive::need_from(needs, ix).to_owned())
        })
        .unwrap_or_else(|| bug.to_owned())
}

/// The bug's own state, as its row shows it.
fn bug_indicator(state: &AppState, bug: &str) -> Option<ChatIndicator> {
    let chat = state.chats.iter().find(|chat| chat.id == bug)?;
    Some(state.display_status_for(chat, Utc::now()))
}

/// Whether the session that would hear the answer waits on the person's
/// answer to its own question: an answer from the list would wait behind it.
/// An open dialog holds nothing up (its turn is over), so it doesn't count.
fn asking(state: &AppState, session: &str) -> bool {
    state.indicator_for(session, Utc::now()) == halterio_proto::view::Indicator::AwaitingInput
}

/// How a line's buttons are drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Choices {
    Open,
    /// The bug waits on its own question first.
    Asking,
    /// This view sent the answer.
    Sent(String),
}

impl Shell {
    /// Forget what was sent for a line the bug's row no longer lists, or
    /// that its lead rewrote after the turn that had the answer: once the
    /// answer is in the bug's transcript, a `needsAt` other than the one
    /// seen while it was on its way, with the bug not working.
    pub(super) fn prune_answered(&mut self, bug: &str, cx: &App) {
        if self.hive.answered.0.is_empty() {
            return;
        }
        let state = self.state.read(cx);
        let needs = row_needs(state, bug);
        let lines: Vec<String> = needs
            .map(|needs| {
                needs
                    .items
                    .iter()
                    .map(|item| key(&halterio_proto::hive::need_line(item).text))
                    .collect()
            })
            .unwrap_or_default();
        let needs_at = needs.map(|needs| needs.updated_at);
        self.hive.answered.0.retain(|(id, line), sent| {
            if id != bug {
                return true;
            }
            if !lines.contains(line) {
                return false;
            }
            let working = bug_indicator(state, &sent.to) == Some(ChatIndicator::Working);
            // The open session's transcript is the bug's while its Overview
            // shows; otherwise where an answer is can't be seen, and it is kept.
            let transcript = (state.selected_chat.as_deref() == Some(sent.to.as_str()))
                .then_some(&state.transcript);
            if let Delivery::Queued(row) = &sent.at
                && transcript.is_some_and(|messages| messages.iter().any(|m| &m.id == row))
            {
                sent.at = Delivery::Delivered;
            }
            if sent.at != Delivery::Delivered {
                // Still on its way: whatever the lead does meanwhile isn't
                // its turn with this answer.
                if transcript.is_some() || sent.at == Delivery::Sending {
                    sent.needs_at = needs_at;
                }
                return true;
            }
            working || sent.needs_at == needs_at
        });
    }

    /// How the line `text` of `bug` draws its buttons.
    pub(super) fn need_choices(&self, bug: &str, text: &str, cx: &App) -> Choices {
        if let Some(sent) = self.hive.answered.0.get(&(bug.to_owned(), key(text))) {
            return Choices::Sent(sent.choice.clone());
        }
        let state = self.state.read(cx);
        if asking(state, &asked_by(state, bug, text)) {
            return Choices::Asking;
        }
        Choices::Open
    }

    /// The buttons under a "Needs you" line and what they wait on: its answers,
    /// then `extras` (its pull request, "Later"). `slot` tells the line's
    /// controls apart from the other lines' on screen. The `suggested` answer
    /// comes first in weight, not in order. `None` with nothing to press.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_need_choices(
        &self,
        slot: &str,
        bug: &str,
        text: &SharedString,
        choices: &[SharedString],
        suggested: Option<usize>,
        extras: Vec<AnyElement>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if choices.is_empty() && extras.is_empty() {
            return None;
        }
        let state = self.need_choices(bug, text, cx);
        let mut row = div()
            .mt(px(6.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(6.0));
        for (n, choice) in choices.iter().enumerate() {
            let chosen = matches!(&state, Choices::Sent(sent) if sent.as_str() == &**choice);
            let is_suggested = suggested == Some(n) && state == Choices::Open;
            let label: SharedString = if is_suggested {
                format!("{choice} · suggested").into()
            } else {
                choice.clone()
            };
            let id = format!("hive-need-{slot}-choice-{n}");
            let button = match &state {
                Choices::Open if is_suggested => {
                    widgets::action_button(theme, widgets::ActionTone::Solid)
                }
                Choices::Open => widgets::action_button(theme, widgets::ActionTone::Filled),
                // Taking no tap: the same shape with no hover, the chosen
                // one still filled, the rest muted.
                _ => div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .rounded(px(8.0))
                    .px(px(10.0))
                    .text_size(crate::typography::ui_rems(12.5))
                    .cursor_default()
                    .map(|el| {
                        if chosen {
                            el.bg(widgets::select_fill(theme, false)).text_color(theme.text)
                        } else {
                            el.text_color(theme.text_faint)
                        }
                    }),
            }
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .aria_label(label)
            .min_h(px(26.0))
            .py(px(3.0))
            .max_w(px(280.0))
            .min_w_0()
            .child(div().min_w_0().truncate().child(choice.clone()))
            .when(is_suggested, |el| {
                el.gap(px(4.0)).child(
                    div()
                        .flex_none()
                        .font_weight(gpui::FontWeight::NORMAL)
                        .opacity(0.75)
                        .child("· suggested"),
                )
            });
            row = row.child(match &state {
                Choices::Open => {
                    let (bug, text, choice) = (bug.to_owned(), text.to_string(), choice.to_string());
                    button
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.answer_need(bug.clone(), text.clone(), choice.clone(), cx);
                        }))
                        .into_any_element()
                }
                // A tap on a button that takes none doesn't open the crew
                // session the line names either.
                _ => button
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .into_any_element(),
            });
        }
        let row = row.children(extras);
        let hint: Option<SharedString> = match &state {
            _ if choices.is_empty() => None,
            Choices::Open => None,
            Choices::Asking => Some("Answer its question first".into()),
            Choices::Sent(choice) => Some(format!("Sent: {choice}").into()),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .child(row)
                .children(hint.map(|hint| {
                    div()
                        .id(SharedString::from(format!("hive-need-hint-{slot}")))
                        .debug_selector({
                            let slot = slot.to_owned();
                            move || format!("hive-need-{slot}-hint")
                        })
                        .mt(px(4.0))
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(hint)
                }))
                .into_any_element(),
        )
    }

    /// Send `choice` as the answer to `bug`'s line `text`: the person's own
    /// message, through the queue of the session that asked.
    pub(super) fn answer_need(
        &mut self,
        bug: String,
        text: String,
        choice: String,
        cx: &mut Context<Self>,
    ) {
        if self.need_choices(&bug, &text, cx) != Choices::Open {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            cx.notify();
            return;
        };
        let entry = (bug.clone(), key(&text));
        let to = asked_by(self.state.read(cx), &bug, &text);
        let needs_at = row_needs(self.state.read(cx), &bug).map(|needs| needs.updated_at);
        self.hive.answered.0.insert(
            entry.clone(),
            Sent {
                choice: choice.clone(),
                to: to.clone(),
                needs_at,
                at: Delivery::Sending,
            },
        );
        cx.notify();
        // As the composer queues a message for a session that exists: the
        // engine finds its host (a paired one fills in the device itself).
        let params = serde_json::json!({
            "chatId": to,
            "text": halterio_proto::hive::answer_message(&text, &choice),
            "holdForTurnEnd": true,
        });
        cx.spawn(async move |this, cx| {
            let reply = engine.client().call(methods::QUEUE_MESSAGE, params).await;
            this.update(cx, |shell, cx| match reply {
                Ok(reply) => {
                    if let Some(sent) = shell.hive.answered.0.get_mut(&entry) {
                        sent.at = match reply.get("id").and_then(|id| id.as_str()) {
                            Some(row) => Delivery::Queued(row.to_owned()),
                            None => Delivery::Delivered,
                        };
                    }
                }
                Err(err) => {
                    shell.hive.answered.0.remove(&entry);
                    let message = crate::user_error::rpc("send your answer", &err);
                    shell.show_notice(crate::toast::ToastKind::Error, message, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Fixture hook: `bug`'s line `text` answered with `choice` from this
    /// view, as after a tap, without sending anything.
    pub fn fixture_answer_need(
        &mut self,
        bug: String,
        text: String,
        choice: String,
        cx: &mut Context<Self>,
    ) {
        let needs_at = row_needs(self.state.read(cx), &bug).map(|needs| needs.updated_at);
        let to = asked_by(self.state.read(cx), &bug, &text);
        self.hive
            .answered
            .0
            .insert(
                (bug, key(&text)),
                Sent {
                    choice,
                    to,
                    needs_at,
                    at: Delivery::Delivered,
                },
            );
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{seed, set_status};
    use super::*;
    use crate::shell::panel_interaction_tests::{change, settled, setup};
    use crate::shell::sidebar_selection_tests::{fake_engine, press, runtime, toasts};
    use gpui::{TestAppContext, VisualTestContext};
    use serde_json::{Value, json};
    use tokio::sync::mpsc::{Receiver, Sender};

    const LINE: &str = "Stripe webhook retries: keep retrying three times, or page you after the first failure?";

    fn line() -> String {
        format!("{LINE} [Retry three times | Page me]")
    }

    fn set_needs(shell: &Shell, items: &[String], cx: &mut Context<Shell>) {
        shell.state.update(cx, |state, cx| {
            state.sidebar_preferences.hive_needs = vec![halterio_proto::hive::HiveNeeds {
                session_id: "b".into(),
                items: items.to_vec(),
                updated_at: Utc::now(),
                from: Vec::new(),
                snoozed: Vec::new(),
            }];
            cx.notify();
        });
    }

    /// Bug `b` open with its Overview, one line with two answers, on an
    /// engine that answers nothing until asked.
    fn overview<'a>(
        cx: &'a mut TestAppContext,
        engine: crate::state::EngineHandle,
    ) -> (tempfile::TempDir, Entity<Shell>, &'a mut VisualTestContext) {
        let (dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell
                .state
                .update(cx, |state, _| state.set_test_engine(engine));
            set_needs(shell, &[line()], cx);
            shell.fixture_hive_overview(
                "b".into(),
                halterio_proto::hive::HomeFiles {
                    home: "/data/hive/b".into(),
                    files: vec![],
                },
                None,
                cx,
            );
        });
        settled(&shell, cx);
        settled(&shell, cx);
        (dir, shell, cx)
    }

    fn sent(requests: &mut Receiver<String>) -> Vec<Value> {
        std::iter::from_fn(|| requests.try_recv().ok())
            .map(|request| serde_json::from_str::<Value>(&request).unwrap())
            .filter(|request| request["method"] == methods::QUEUE_MESSAGE)
            .collect()
    }

    fn reply(
        runtime: &tokio::runtime::Runtime,
        replies: &Sender<String>,
        cx: &mut VisualTestContext,
        request: &Value,
        reply: Value,
    ) {
        let mut frame = json!({ "id": request["id"] });
        for (name, value) in reply.as_object().unwrap() {
            frame[name] = value.clone();
        }
        runtime.block_on(async {
            replies.send(frame.to_string()).await.unwrap();
            while replies.capacity() < replies.max_capacity() {
                tokio::task::yield_now().await;
            }
        });
        cx.run_until_parked();
    }

    fn redraw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear();
        });
    }

    fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
        redraw(cx);
        cx.debug_bounds(selector).is_some()
    }

    #[test]
    fn a_line_s_key_is_its_words() {
        assert_eq!(key("  Ship  It? "), "ship it?");
    }

    #[gpui::test]
    fn a_tap_sends_one_answer_quoting_the_line(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let (_dir, shell, cx) = overview(cx, engine);
        assert!(shown(cx, "hive-need-0-choice-0"));
        assert!(shown(cx, "hive-need-0-choice-1"));
        assert!(!shown(cx, "hive-need-0-choice-2"));
        assert!(!shown(cx, "hive-need-0-hint"));

        press(&shell, cx, "hive-need-0-choice-1");
        cx.run_until_parked();
        let queued = sent(&mut requests);
        assert_eq!(queued.len(), 1, "{queued:?}");
        assert_eq!(
            queued[0]["params"],
            json!({
                "chatId": "b",
                "text": format!("> {LINE}\n\nPage me"),
                "holdForTurnEnd": true,
            })
        );
        reply(&runtime, &replies, cx, &queued[0], json!({ "ok": { "id": "q1" } }));
        shell.read_with(cx, |shell, cx| {
            assert_eq!(
                shell.need_choices("b", LINE, cx),
                Choices::Sent("Page me".into())
            );
        });
        assert!(shown(cx, "hive-need-0-hint"));

        // A second tap, on either button, sends nothing.
        press(&shell, cx, "hive-need-0-choice-1");
        press(&shell, cx, "hive-need-0-choice-0");
        cx.run_until_parked();
        assert!(sent(&mut requests).is_empty());
        // The tap didn't open anything in the bug's place.
        shell.read_with(cx, |shell, cx| {
            assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("b"));
        });

        // The lead took the line out: the next line with the same words is
        // a new question.
        change(&shell, cx, |shell, _, cx| set_needs(shell, &[], cx));
        settled(&shell, cx);
        change(&shell, cx, |shell, _, cx| set_needs(shell, &[line()], cx));
        settled(&shell, cx);
        shell.read_with(cx, |shell, cx| {
            assert_eq!(shell.need_choices("b", LINE, cx), Choices::Open);
        });
    }

    #[gpui::test]
    fn nothing_is_sent_while_the_bug_asks_its_own_question(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, _replies) = fake_engine();
        let (_dir, shell, cx) = overview(cx, engine);
        change(&shell, cx, |shell, _, cx| set_status(shell, "b", "awaitingInput", cx));
        settled(&shell, cx);
        assert!(shown(cx, "hive-need-0-hint"));
        press(&shell, cx, "hive-need-0-choice-0");
        cx.run_until_parked();
        assert!(sent(&mut requests).is_empty());
        shell.read_with(cx, |shell, cx| {
            assert_eq!(shell.need_choices("b", LINE, cx), Choices::Asking);
        });
    }

    #[gpui::test]
    fn a_failed_send_says_so_and_offers_the_answers_again(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let (_dir, shell, cx) = overview(cx, engine);
        press(&shell, cx, "hive-need-0-choice-0");
        cx.run_until_parked();
        let queued = sent(&mut requests);
        assert_eq!(queued.len(), 1);
        reply(&runtime, &replies, cx, &queued[0], json!({ "err": "disk full" }));
        settled(&shell, cx);
        assert!(
            toasts(cx).iter().any(|toast| toast.starts_with("Couldn’t send your answer")),
            "{:?}",
            toasts(cx)
        );
        shell.read_with(cx, |shell, cx| {
            assert_eq!(shell.need_choices("b", LINE, cx), Choices::Open);
        });
    }

    /// The bug's transcript now has the user message `id` (a queue row the
    /// host dispatched keeps its id).
    fn deliver(shell: &Shell, id: &str, cx: &mut Context<Shell>) {
        shell.state.update(cx, |state, cx| {
            state.transcript.push(halterio_doc::SessionMessageEntry {
                id: id.into(),
                role: halterio_doc::MessageRole::User,
                parts: vec![],
                created_at: 0,
                device_id: "local".into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            });
            cx.notify();
        });
    }

    fn other_line(shell: &Shell, cx: &mut Context<Shell>) {
        let items = vec![line(), "Name the bug".to_owned()];
        set_needs(shell, &items, cx);
    }

    fn choices(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Choices {
        // As the Overview renders: it prunes first.
        change(shell, cx, |shell, _, cx| shell.prune_answered("b", cx));
        shell.read_with(cx, |shell, cx| shell.need_choices("b", LINE, cx))
    }

    #[gpui::test]
    fn a_line_the_lead_kept_after_its_turn_takes_an_answer_again(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let (_dir, shell, cx) = overview(cx, engine);
        press(&shell, cx, "hive-need-0-choice-1");
        cx.run_until_parked();
        let queued = sent(&mut requests);
        reply(&runtime, &replies, cx, &queued[0], json!({ "ok": { "id": "q1" } }));
        // The host dispatches it and its turn starts.
        change(&shell, cx, |shell, _, cx| {
            deliver(shell, "q1", cx);
            set_status(shell, "b", "working", cx);
        });
        settled(&shell, cx);
        assert_eq!(choices(&shell, cx), Choices::Sent("Page me".into()));
        // Its turn rewrites the digest and keeps the line: still sent.
        change(&shell, cx, |shell, _, cx| other_line(shell, cx));
        settled(&shell, cx);
        assert_eq!(choices(&shell, cx), Choices::Sent("Page me".into()));
        // The turn is over and the line is still there: the lead had the
        // answer and kept the line, so it may be answered again.
        change(&shell, cx, |shell, _, cx| set_status(shell, "b", "idle", cx));
        settled(&shell, cx);
        assert_eq!(choices(&shell, cx), Choices::Open);
    }

    /// The review's case: an answer that waits in the queue behind a turn
    /// that rewrites the list stays sent through the gap between the turns,
    /// and through its own turn.
    #[gpui::test]
    fn an_answer_held_in_the_queue_stays_sent_between_turns(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let (_dir, shell, cx) = overview(cx, engine);
        change(&shell, cx, |shell, _, cx| set_status(shell, "b", "working", cx));
        settled(&shell, cx);
        press(&shell, cx, "hive-need-0-choice-1");
        cx.run_until_parked();
        let queued = sent(&mut requests);
        assert_eq!(queued.len(), 1);
        reply(&runtime, &replies, cx, &queued[0], json!({ "ok": { "id": "q1" } }));
        // The running turn changes another line, and ends; the answer is
        // still in the queue.
        change(&shell, cx, |shell, _, cx| other_line(shell, cx));
        settled(&shell, cx);
        change(&shell, cx, |shell, _, cx| set_status(shell, "b", "idle", cx));
        settled(&shell, cx);
        assert_eq!(choices(&shell, cx), Choices::Sent("Page me".into()));
        // The lead asks a question in between: still sent, not "answer its
        // question first".
        change(&shell, cx, |shell, _, cx| set_status(shell, "b", "awaitingInput", cx));
        settled(&shell, cx);
        assert_eq!(choices(&shell, cx), Choices::Sent("Page me".into()));
        press(&shell, cx, "hive-need-0-choice-0");
        cx.run_until_parked();
        assert!(sent(&mut requests).is_empty());
        // Delivered, in the gap before its turn shows as working.
        change(&shell, cx, |shell, _, cx| {
            set_status(shell, "b", "idle", cx);
            deliver(shell, "q1", cx);
        });
        settled(&shell, cx);
        assert_eq!(choices(&shell, cx), Choices::Sent("Page me".into()));
        change(&shell, cx, |shell, _, cx| set_status(shell, "b", "working", cx));
        settled(&shell, cx);
        assert_eq!(choices(&shell, cx), Choices::Sent("Page me".into()));
        // Its own turn takes the line out.
        change(&shell, cx, |shell, _, cx| {
            set_needs(shell, &["Name the bug".to_owned()], cx);
            set_status(shell, "b", "idle", cx);
        });
        settled(&shell, cx);
        change(&shell, cx, |shell, _, cx| shell.prune_answered("b", cx));
        shell.read_with(cx, |shell, _| assert!(shell.hive.answered.0.is_empty()));
    }
}
