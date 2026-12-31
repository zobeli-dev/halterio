//! The limit strip in the composer dock: when it shows, and what its buttons
//! ask of the chat's host (docs/design/quality-of-life.md, Q8).

use super::tests::composer_focus_window;
use super::*;
use chrono::{TimeDelta, Utc};
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::limit_resume::{LimitWait, LimitWaitState};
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

fn session(limit: Option<LimitWait>) -> Session {
    Session {
        last_turn_outcome: Some(NativeTurnOutcome {
            status: DoneStatus::Errored,
            finished_at: Utc::now(),
            limit,
            retry: None,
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

fn waiting() -> LimitWait {
    LimitWait {
        resets_at: Some(Utc::now() + TimeDelta::hours(2)),
        state: LimitWaitState::Waiting,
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

    fn show(&mut self, limit: Option<LimitWait>) {
        self.change(|state| state.sessions = vec![session(limit)]);
    }

    fn click(&mut self, selector: &'static str) {
        let target = self.cx.debug_bounds(selector).unwrap();
        self.cx.simulate_click(target.center(), Default::default());
        self.cx.run_until_parked();
    }

    fn call(&mut self) -> serde_json::Value {
        std::iter::from_fn(|| self.requests.try_recv().ok())
            .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
            .find(|request| request["method"] == methods::LIMIT_RESUME)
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
fn the_strip_shows_only_while_a_limit_holds_the_turn(cx: &mut TestAppContext) {
    let mut strip = strip(cx);
    strip.show(None);
    assert!(strip.cx.debug_bounds("limit-strip").is_none());

    strip.show(Some(waiting()));
    assert!(strip.cx.debug_bounds("limit-strip").is_some());
    assert!(strip.cx.debug_bounds("limit-strip-resume").is_some());

    strip.show(None);
    assert!(strip.cx.debug_bounds("limit-strip").is_none());
}

#[gpui::test]
fn another_chats_wait_is_not_this_chats_strip(cx: &mut TestAppContext) {
    let mut strip = strip(cx);
    strip.show(Some(waiting()));
    strip.change(|state| state.sessions[0].chat_id = "other".into());
    assert!(strip.cx.debug_bounds("limit-strip").is_none());
}

#[gpui::test]
fn the_buttons_ask_the_chats_host_not_this_device(cx: &mut TestAppContext) {
    let mut strip = strip(cx);
    strip.show(Some(waiting()));
    strip.click("limit-strip-resume");
    let call = strip.call();
    assert_eq!(call["params"]["chatId"], CHAT);
    assert_eq!(call["params"]["action"], "resumeNow");
    assert_eq!(call["params"]["targetDeviceId"], HOST);

    strip.click("limit-strip-dismiss");
    let call = strip.call();
    assert_eq!(call["params"]["action"], "cancel");
    assert_eq!(call["params"]["targetDeviceId"], HOST);
}

#[gpui::test]
fn with_no_reset_time_there_is_still_a_way_forward(cx: &mut TestAppContext) {
    let mut strip = strip(cx);
    strip.show(Some(LimitWait {
        resets_at: None,
        state: LimitWaitState::NoResetTime,
    }));
    assert!(strip.cx.debug_bounds("limit-strip-resume").is_some());
    assert!(strip.cx.debug_bounds("limit-strip-dismiss").is_some());
}
