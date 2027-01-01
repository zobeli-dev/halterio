//! The retry row in the composer dock: when it shows, and what its buttons
//! ask of the session's host (IM20, turn reliability).

use super::tests::composer_focus_window;
use super::*;
use chrono::{TimeDelta, Utc};
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::turn_retry::{TransientCause, TurnRetry, TurnRetryState};
use halterio_proto::{DoneStatus, NativeTurnOutcome, Session, SessionStatus};
use halterio_rpc::methods;

const CHAT: &str = "chat";
const HOST: &str = "the-studio";

fn chat() -> halterio_proto::Chat {
    serde_json::from_value(serde_json::json!({
        "id": CHAT, "deviceId": HOST, "title": "t", "archived": false,
        "createdAt": Utc::now(),
    }))
    .unwrap()
}

fn session(retry: Option<TurnRetry>) -> Session {
    Session {
        last_turn_outcome: Some(NativeTurnOutcome {
            status: DoneStatus::Errored,
            finished_at: Utc::now(),
            limit: None,
            retry,
        }),
        terminal_activity: None,
        last_completed_turn: None,
        chat_id: CHAT.into(),
        device_id: HOST.into(),
        status: SessionStatus::Errored,
        started_at: None,
        updated_at: Utc::now(),
        running_subagents: 0,
        open_dialogs: Vec::new(),
    }
}

fn retry(state: TurnRetryState) -> TurnRetry {
    TurnRetry {
        state,
        attempt: 2,
        due_at: (state == TurnRetryState::Waiting).then(|| Utc::now() + TimeDelta::seconds(30)),
        cause: TransientCause::Overloaded,
    }
}

struct Strip {
    cx: VisualTestContext,
    window: gpui::WindowHandle<Composer>,
    state: Entity<AppState>,
    requests: tokio::sync::mpsc::Receiver<String>,
    _replies: tokio::sync::mpsc::Sender<String>,
    _dir: tempfile::TempDir,
    _guard: tokio::runtime::EnterGuard<'static>,
    _runtime: &'static tokio::runtime::Runtime,
}

impl Strip {
    fn change(&mut self, change: impl FnOnce(&mut AppState)) {
        let window = self.window;
        self.state.update(&mut self.cx, |state, cx| {
            change(state);
            cx.notify();
        });
        window.update(&mut self.cx, |_, _, cx| cx.notify()).unwrap();
        self.cx.run_until_parked();
    }

    fn show(&mut self, retry: Option<TurnRetry>) {
        self.change(|state| state.sessions = vec![session(retry)]);
    }

    fn click(&mut self, selector: &'static str) {
        let target = self.cx.debug_bounds(selector).unwrap();
        self.cx.simulate_click(target.center(), Default::default());
        self.cx.run_until_parked();
    }

    fn call(&mut self) -> serde_json::Value {
        std::iter::from_fn(|| self.requests.try_recv().ok())
            .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
            .find(|request| request["method"] == methods::TURN_RETRY)
            .unwrap()
    }
}

fn strip(cx: &mut TestAppContext) -> Strip {
    // Leaked: the composer's RPC tasks outlive anything this scope could hold.
    let runtime: &'static tokio::runtime::Runtime = Box::leak(Box::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    ));
    let guard = runtime.enter();
    let (out, requests) = tokio::sync::mpsc::channel(16);
    let (replies, inbound) = tokio::sync::mpsc::channel(16);
    let engine =
        crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound));
    let (dir, window) = composer_focus_window(cx);
    let state = window
        .read_with(cx, |composer, _| composer.state.clone())
        .unwrap();
    state.update(cx, |state, _| {
        state.set_test_engine(engine);
        state.chats = vec![chat()];
        state.selected_chat = Some(CHAT.into());
    });
    let cx = VisualTestContext::from_window(window.into(), cx);
    Strip {
        cx,
        window,
        state,
        requests,
        _replies: replies,
        _dir: dir,
        _guard: guard,
        _runtime: runtime,
    }
}

#[gpui::test]
fn the_row_shows_only_while_the_turn_has_a_retry(cx: &mut TestAppContext) {
    let mut strip = strip(cx);
    strip.show(None);
    assert!(strip.cx.debug_bounds("retry-strip").is_none());

    strip.show(Some(retry(TurnRetryState::Waiting)));
    assert!(strip.cx.debug_bounds("retry-strip").is_some());
    assert!(strip.cx.debug_bounds("retry-strip-retry").is_some());
    assert!(
        strip.cx.debug_bounds("limit-strip").is_none(),
        "not the limit row"
    );

    // On its way: Retry now has nothing left to do.
    strip.show(Some(retry(TurnRetryState::Retrying)));
    assert!(strip.cx.debug_bounds("retry-strip-retry").is_none());
    assert!(strip.cx.debug_bounds("retry-strip-dismiss").is_some());

    strip.show(None);
    assert!(strip.cx.debug_bounds("retry-strip").is_none());
}

#[gpui::test]
fn another_sessions_retry_is_not_this_sessions_row(cx: &mut TestAppContext) {
    let mut strip = strip(cx);
    strip.show(Some(retry(TurnRetryState::Waiting)));
    strip.change(|state| state.sessions[0].chat_id = "other".into());
    assert!(strip.cx.debug_bounds("retry-strip").is_none());
}

#[gpui::test]
fn the_buttons_ask_the_sessions_host_not_this_device(cx: &mut TestAppContext) {
    let mut strip = strip(cx);
    strip.show(Some(retry(TurnRetryState::Waiting)));
    strip.click("retry-strip-retry");
    let call = strip.call();
    assert_eq!(call["params"]["chatId"], CHAT);
    assert_eq!(call["params"]["action"], "retryNow");
    assert_eq!(call["params"]["targetDeviceId"], HOST);

    strip.click("retry-strip-dismiss");
    let call = strip.call();
    assert_eq!(call["params"]["action"], "cancel");
    assert_eq!(call["params"]["targetDeviceId"], HOST);
}

#[gpui::test]
fn narrow_retry_controls_do_not_overlap_the_failure_or_each_other(cx: &mut TestAppContext) {
    let mut strip = strip(cx);
    strip.cx.simulate_resize(size(px(330.0), px(420.0)));
    strip.cx.update(|window, _| window.set_rem_size(px(20.0)));
    strip.change(|state| {
        state.queue = vec![
            serde_json::from_value(serde_json::json!({
                "id": "queued", "text": "Next task", "issuedBy": HOST, "issuedAt": 1,
            }))
            .unwrap(),
        ];
    });
    for state in [TurnRetryState::Waiting, TurnRetryState::GaveUp] {
        strip.show(Some(retry(state)));
        let row = strip.cx.debug_bounds("retry-strip").unwrap();
        let status = strip.cx.debug_bounds("retry-strip-status").unwrap();
        let cancel = strip.cx.debug_bounds("retry-strip-dismiss").unwrap();
        let retry = strip.cx.debug_bounds("retry-strip-retry").unwrap();
        assert!(status.bottom() <= cancel.top() && status.bottom() <= retry.top());
        assert!(cancel.left() >= row.left() && retry.right() <= row.right());
        assert!(cancel.right() <= retry.left() || cancel.bottom() <= retry.top());
        assert!(retry.bottom() <= row.bottom() && row.bottom() <= px(420.0));
        strip.click("retry-strip-retry");
        assert_eq!(strip.call()["params"]["action"], "retryNow");
        strip.click("retry-strip-dismiss");
        assert_eq!(strip.call()["params"]["action"], "cancel");
    }
}

#[gpui::test]
fn after_giving_up_there_is_still_a_way_forward(cx: &mut TestAppContext) {
    let mut strip = strip(cx);
    strip.show(Some(TurnRetry {
        attempt: 3,
        ..retry(TurnRetryState::GaveUp)
    }));
    assert!(strip.cx.debug_bounds("retry-strip-retry").is_some());
    assert!(strip.cx.debug_bounds("retry-strip-dismiss").is_some());
}
