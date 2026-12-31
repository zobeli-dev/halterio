//! The suggested next prompt in the composer: when it shows, and what Tab, →,
//! Escape and its key do (docs/design/prompt-suggestions.md).

use super::tests::composer_focus_window;
use super::*;
use chrono::Utc;
use gpui::{Focusable as _, TestAppContext, VisualTestContext};
use halterio_doc::{MessageRole, SessionMessageEntry};
use halterio_proto::prompt_suggestion::PromptSuggestion;
use halterio_proto::{Session, SessionStatus};

const CHAT: &str = "chat";
const TEXT: &str = "yes, write it";
const RESTING: &str = "Reply to your agent…";

fn entry(id: &str, role: MessageRole) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts: Vec::new(),
        created_at: 0,
        device_id: "d".into(),
        status: None,
        continuation_of: None,
        duration_ms: None,
    }
}

struct Rig {
    cx: VisualTestContext,
    window: gpui::WindowHandle<Composer>,
    state: Entity<AppState>,
    _dir: tempfile::TempDir,
}

impl Rig {
    fn new(cx: &mut TestAppContext) -> Self {
        cx.update(|cx| super::init(cx, Default::default()));
        let (dir, window) = composer_focus_window(cx);
        let state = window
            .read_with(cx, |composer, _| composer.state.clone())
            .unwrap();
        let mut rig = Self {
            cx: VisualTestContext::from_window(window.into(), cx),
            window,
            state,
            _dir: dir,
        };
        rig.change(|state| {
            state.chats = vec![
                serde_json::from_value(serde_json::json!({
                    "id": CHAT, "deviceId": "d", "title": "t", "archived": false,
                    "createdAt": Utc::now(),
                }))
                .unwrap(),
            ];
            state.selected_chat = Some(CHAT.into());
            state.transcript = vec![
                entry("u1", MessageRole::User),
                entry("a1", MessageRole::Assistant),
            ];
            state.prompt_suggestion = Some(PromptSuggestion {
                after: "a1".into(),
                text: TEXT.into(),
            });
        });
        window
            .update(&mut rig.cx, |composer, window, cx| {
                let focus = composer.focus_handle(cx);
                window.focus(&focus, cx);
            })
            .unwrap();
        rig.cx.run_until_parked();
        rig
    }

    fn change(&mut self, change: impl FnOnce(&mut AppState)) {
        self.state.update(&mut self.cx, |state, cx| {
            change(state);
            cx.notify();
        });
        self.window
            .update(&mut self.cx, |_, _, cx| cx.notify())
            .unwrap();
        self.cx.run_until_parked();
    }

    fn press(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    /// The draft, and what the composer shows when it's empty.
    fn shows(&mut self) -> (String, String) {
        self.window
            .read_with(&self.cx, |composer, cx| {
                let input = composer.input.read(cx);
                (input.text().to_owned(), input.placeholder.to_string())
            })
            .unwrap()
    }
}

#[gpui::test]
fn tab_and_right_take_the_suggestion_without_sending(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    for key in ["tab", "right"] {
        assert_eq!(rig.shows(), (String::new(), TEXT.into()));
        rig.press(key);
        assert_eq!(rig.shows().0, TEXT, "{key}");
        rig.window
            .update(&mut rig.cx, |composer, _, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text("", cx))
            })
            .unwrap();
        rig.cx.run_until_parked();
    }
}

#[gpui::test]
fn escape_puts_it_away_until_the_next_reply(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("escape");
    assert_eq!(rig.shows(), (String::new(), RESTING.into()));
    // → and not Tab: with no shell around it, a bare Tab types itself.
    rig.press("right");
    assert_eq!(rig.shows().0, "");
    rig.change(|state| {
        state.transcript.push(entry("u2", MessageRole::User));
        state.transcript.push(entry("a2", MessageRole::Assistant));
        state.prompt_suggestion = Some(PromptSuggestion {
            after: "a2".into(),
            text: "run it".into(),
        });
    });
    assert_eq!(rig.shows().1, "run it");
}

#[gpui::test]
fn a_draft_is_never_replaced(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("n o");
    rig.press("right");
    assert_eq!(rig.shows().0, "no");
}

#[gpui::test]
fn it_shows_only_when_a_reply_is_waiting_for_one(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.change(|state| state.sidebar_preferences.prompt_suggestions.on = false);
    assert_eq!(rig.shows().1, RESTING, "switched off");
    rig.change(|state| state.sidebar_preferences.prompt_suggestions.on = true);
    assert_eq!(rig.shows().1, TEXT);

    rig.change(|state| {
        state.sessions = vec![Session {
            last_turn_outcome: None,
            terminal_activity: None,
            last_completed_turn: None,
            chat_id: CHAT.into(),
            device_id: "d".into(),
            status: SessionStatus::Working,
            started_at: Some(Utc::now()),
            updated_at: Utc::now(),
            running_subagents: 0,
            open_dialogs: Vec::new(),
        }];
    });
    assert_eq!(rig.shows().1, RESTING, "the agent works");
    rig.change(|state| state.sessions.clear());
    assert_eq!(rig.shows().1, TEXT);

    rig.change(|state| state.transcript.push(entry("u2", MessageRole::User)));
    assert_eq!(rig.shows().1, RESTING, "already answered");
}
