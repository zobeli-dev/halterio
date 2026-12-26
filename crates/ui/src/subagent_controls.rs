//! Stop on a subagent's tab: one of the agent's own subagents (Claude Code's
//! `Agent` tasks, Codex's child agents) can be stopped while it works,
//! leaving the session's turn and its other subagents running. The row sits
//! above the read-only transcript and shows only while the subagent is live
//! (its transcript's last entry is streaming) and only for an agent whose CLI
//! can stop one subagent. Neither CLI takes a message for one subagent from
//! this host, so there is no message field (docs/research/subagent-controls.md).
//!
//! Stop goes to the session's host (`StopSubagent`, device-addressed like the
//! turn's own controls); the subagent's end comes back the usual way, through
//! its transcript, and the row goes with it.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, Render, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use halterio_doc::MessageStatus;
use halterio_proto::HarnessId;
use halterio_rpc::methods;

use crate::icons::{self, icon};
use crate::state::AppState;
use crate::theme::Theme;

/// How long Stop waits for the subagent to end. One still working after
/// that says so (the CLI may have dropped or refused the stop; the host only
/// reports that the stop was passed on) and can be stopped again.
const STOP_PATIENCE: Duration = Duration::from_secs(15);

/// Whether this agent's subagents can be stopped one at a time.
pub fn supported(harness: Option<HarnessId>) -> bool {
    matches!(harness, Some(HarnessId::ClaudeCode | HarnessId::Codex))
}

/// The session a subagent doc belongs to: `{chatId}--sub--{spawn}`, nested
/// subagents included (their docs are named after the session too).
pub fn session_of(doc_id: &str) -> &str {
    doc_id.split("--sub--").next().unwrap_or(doc_id)
}

pub struct SubagentControls {
    state: Entity<AppState>,
    doc_id: String,
    harness: Option<HarnessId>,
    stopping: bool,
    failure: Option<SharedString>,
    _observe: Subscription,
}

impl SubagentControls {
    pub fn new(
        state: Entity<AppState>,
        doc_id: String,
        harness: Option<HarnessId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            doc_id,
            harness,
            stopping: false,
            failure: None,
            _observe: observe,
        }
    }

    /// The subagent is working: its transcript's last entry streams.
    fn live(&self, cx: &gpui::App) -> bool {
        self.state
            .read(cx)
            .sub_transcript(&self.doc_id)
            .last()
            .is_some_and(|entry| entry.status == Some(MessageStatus::Streaming))
    }

    /// Fixtures: show the row as it is while a stop is on its way, or after
    /// one failed with `failure`.
    #[doc(hidden)]
    pub fn fixture_state(&mut self, stopping: bool, failure: Option<&str>) {
        self.stopping = stopping;
        self.failure = failure.map(|failure| SharedString::from(failure.to_owned()));
    }

    /// Whether the row shows.
    pub fn shown(&self, cx: &gpui::App) -> bool {
        supported(self.harness) && self.live(cx)
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.stopping {
            return;
        }
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        let chat_id = session_of(&self.doc_id).to_owned();
        let device = state
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .map(|chat| chat.device_id.clone());
        let params = serde_json::json!({
            "chatId": chat_id,
            "docId": self.doc_id,
            "targetDeviceId": device,
        });
        self.stopping = true;
        self.failure = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let failure = match engine.client().call(methods::STOP_SUBAGENT, params).await {
                Ok(reply) if reply["stopped"].as_bool() == Some(false) => {
                    Some("This subagent isn’t running anymore.".to_owned())
                }
                Ok(_) => None,
                Err(error) => Some(crate::user_error::rpc("stop the subagent", &error)),
            };
            let failed = failure.is_some();
            this.update(cx, |this, cx| {
                this.failure = failure.map(Into::into);
                this.stopping = !failed;
                cx.notify();
            })
            .ok();
            if failed {
                return;
            }
            // The subagent ends through its transcript and the row goes with
            // it. One that doesn't says so and can be stopped again.
            cx.background_executor().timer(STOP_PATIENCE).await;
            this.update(cx, |this, cx| {
                if this.stopping && this.live(cx) {
                    this.failure = Some("Couldn’t stop this subagent. It’s still working.".into());
                }
                this.stopping = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let accent = theme.accent;
        let stopping = self.stopping;
        let label = if stopping { "Stopping…" } else { "Stop" };
        let mut stop = div()
            .id("subagent-stop")
            .debug_selector(|| "subagent-stop".into())
            .role(gpui::Role::Button)
            .aria_label(SharedString::from("Stop this subagent"))
            .tab_index(0)
            .focus_visible(move |style| style.bg(accent.opacity(0.14)))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(4.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(theme.border_strong)
            .text_size(crate::typography::ui_rems(12.0))
            .text_color(if stopping {
                theme.text_muted
            } else {
                theme.text
            })
            .child(
                icon(icons::STOP)
                    .size(px(12.0))
                    .text_color(theme.text_muted),
            )
            .child(label);
        if !stopping {
            stop = stop
                .cursor_pointer()
                .hover(|style| style.bg(crate::theme::ink(0.06)))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.stop(cx);
                }));
        }
        let detail: SharedString = match &self.failure {
            Some(failure) => failure.clone(),
            None if stopping => "Stopping this subagent. The session keeps going.".into(),
            None => "Working. Stop ends only this subagent.".into(),
        };
        div()
            .debug_selector(|| "subagent-controls".into())
            .flex_none()
            .min_h(px(40.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .border_b_1()
            .border_color(theme.border)
            .child(icon(icons::BOT).flex_none().size(px(14.0)).text_color(
                if self.failure.is_some() {
                    theme.danger
                } else {
                    theme.text_muted
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(12.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(if self.failure.is_some() {
                        theme.danger
                    } else {
                        theme.text_muted
                    })
                    .child(detail),
            )
            .child(stop)
            .into_any_element()
    }
}

impl Render for SubagentControls {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.shown(cx) {
            // Over: a later run of the same subagent starts clean.
            self.stopping = false;
            self.failure = None;
            return gpui::Empty.into_any_element();
        }
        self.render_row(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claude_code_and_codex_stop_one_subagent() {
        assert!(supported(Some(HarnessId::ClaudeCode)));
        assert!(supported(Some(HarnessId::Codex)));
        for other in [
            None,
            Some(HarnessId::Cursor),
            Some(HarnessId::Opencode),
            Some(HarnessId::Mock),
        ] {
            assert!(!supported(other), "{other:?}");
        }
    }

    const CHAT: &str = "chat";
    const HOST: &str = "the-studio";
    const DOC: &str = "chat--sub--toolu_1";

    fn entry(status: MessageStatus) -> halterio_doc::SessionMessageEntry {
        halterio_doc::SessionMessageEntry {
            id: "a-1".into(),
            role: halterio_doc::MessageRole::Assistant,
            parts: vec![halterio_doc::MessagePart::Text {
                id: "t".into(),
                text: "working".into(),
            }],
            created_at: 0,
            device_id: HOST.into(),
            status: Some(status),
            continuation_of: None,
            duration_ms: None,
        }
    }

    struct Row {
        cx: gpui::VisualTestContext,
        state: Entity<AppState>,
        view: gpui::WindowHandle<SubagentControls>,
        runtime: &'static tokio::runtime::Runtime,
        requests: tokio::sync::mpsc::Receiver<String>,
        replies: tokio::sync::mpsc::Sender<String>,
        _dir: tempfile::TempDir,
        _guard: tokio::runtime::EnterGuard<'static>,
    }

    impl Row {
        fn set(&mut self, status: MessageStatus) {
            self.state.update(&mut self.cx, |state, cx| {
                state.set_subagent_snapshot(DOC.into(), vec![entry(status)]);
                cx.notify();
            });
            self.cx.run_until_parked();
        }

        fn stop_shown(&mut self) -> bool {
            self.cx.debug_bounds("subagent-stop").is_some()
        }

        /// Click Stop and answer the StopSubagent call with `reply`.
        fn click_stop(&mut self, reply: serde_json::Value) {
            let target = self.cx.debug_bounds("subagent-stop").unwrap();
            self.cx.simulate_click(target.center(), Default::default());
            self.cx.run_until_parked();
            let call = std::iter::from_fn(|| self.requests.try_recv().ok())
                .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
                .find(|request| request["method"] == methods::STOP_SUBAGENT)
                .expect("a StopSubagent call");
            let frame = serde_json::json!({ "id": call["id"], "ok": reply });
            let replies = self.replies.clone();
            self.runtime.block_on(async move {
                replies.send(frame.to_string()).await.unwrap();
                tokio::task::yield_now().await;
            });
            self.cx.run_until_parked();
        }

        fn state(&mut self) -> (bool, Option<String>) {
            self.view
                .update(&mut self.cx, |view, _, _| {
                    (view.stopping, view.failure.as_ref().map(|f| f.to_string()))
                })
                .unwrap()
        }
    }

    fn row(cx: &mut gpui::TestAppContext, harness: HarnessId) -> Row {
        // Leaked: the row's RPC task outlives anything this scope could hold.
        let runtime: &'static tokio::runtime::Runtime = Box::leak(Box::new(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
        ));
        let guard = runtime.enter();
        let (out, requests) = tokio::sync::mpsc::channel(16);
        let (replies, inbound) = tokio::sync::mpsc::channel(16);
        let engine = crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
            out, inbound,
        ));
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
        });
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.set_test_engine(engine);
            state.chats = vec![
                serde_json::from_value(serde_json::json!({
                    "id": CHAT, "deviceId": HOST, "title": "t", "archived": false,
                    "createdAt": chrono::Utc::now(),
                }))
                .unwrap(),
            ];
            state.set_subagent_snapshot(DOC.into(), vec![entry(MessageStatus::Streaming)]);
            state
        });
        let window = cx.add_window({
            let state = state.clone();
            move |_, cx| SubagentControls::new(state, DOC.into(), Some(harness), cx)
        });
        let cx = gpui::VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        Row {
            cx,
            state,
            view: window,
            runtime,
            requests,
            replies,
            _dir: dir,
            _guard: guard,
        }
    }

    #[gpui::test]
    fn stop_asks_the_sessions_host_to_stop_this_subagent(cx: &mut gpui::TestAppContext) {
        let mut row = row(cx, HarnessId::ClaudeCode);
        assert!(row.stop_shown());
        let target = row.cx.debug_bounds("subagent-stop").unwrap();
        row.cx.simulate_click(target.center(), Default::default());
        row.cx.run_until_parked();
        let call = std::iter::from_fn(|| row.requests.try_recv().ok())
            .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
            .find(|request| request["method"] == methods::STOP_SUBAGENT)
            .expect("a StopSubagent call");
        assert_eq!(
            call["params"],
            serde_json::json!({ "chatId": CHAT, "docId": DOC, "targetDeviceId": HOST })
        );
        // Once the subagent's transcript ends, the row goes.
        row.set(MessageStatus::Aborted);
        assert!(!row.stop_shown());
    }

    #[gpui::test]
    fn the_row_shows_only_for_a_live_subagent_of_an_agent_that_can_stop_one(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut row = row(cx, HarnessId::Codex);
        assert!(row.stop_shown());
        row.set(MessageStatus::Complete);
        assert!(!row.stop_shown());
        // A follow-up turn makes it live again.
        row.set(MessageStatus::Streaming);
        assert!(row.stop_shown());
    }

    #[gpui::test]
    fn a_stop_the_agent_never_carries_out_says_so_and_can_be_tried_again(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut row = row(cx, HarnessId::ClaudeCode);
        row.click_stop(serde_json::json!({ "stopped": true }));
        assert_eq!(row.state(), (true, None), "waiting for the subagent to end");
        // The host passed the stop on, but the subagent keeps streaming.
        row.cx.executor().advance_clock(STOP_PATIENCE);
        row.cx.run_until_parked();
        let (stopping, failure) = row.state();
        assert!(!stopping, "Stop can be pressed again");
        assert_eq!(
            failure.as_deref(),
            Some("Couldn’t stop this subagent. It’s still working.")
        );
        assert!(row.stop_shown());
    }

    #[gpui::test]
    fn a_stop_that_lands_ends_quietly(cx: &mut gpui::TestAppContext) {
        let mut row = row(cx, HarnessId::Codex);
        row.click_stop(serde_json::json!({ "stopped": true }));
        row.set(MessageStatus::Aborted);
        assert!(!row.stop_shown());
        row.cx.executor().advance_clock(STOP_PATIENCE);
        row.cx.run_until_parked();
        assert_eq!(row.state(), (false, None));
    }

    #[gpui::test]
    fn an_agent_without_per_subagent_stop_gets_no_row(cx: &mut gpui::TestAppContext) {
        let mut row = row(cx, HarnessId::Cursor);
        assert!(!row.stop_shown());
    }

    #[test]
    fn a_subagent_doc_names_its_session() {
        assert_eq!(session_of("chat-1--sub--toolu_01"), "chat-1");
        assert_eq!(session_of("chat-1--sub--call_a--sub--call_b"), "chat-1");
        assert_eq!(session_of("chat-1"), "chat-1");
    }
}
