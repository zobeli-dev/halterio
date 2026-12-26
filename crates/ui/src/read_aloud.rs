//! IM31: read a finished answer aloud, for any agent, and reply by voice.
//!
//! The voice is the operating system's own ([`speaker`]); nothing is
//! downloaded and no text leaves the computer. It stays behind [`Speaker`]
//! so a local model can replace it later. Off by default (Settings → Voice).
//!
//! - Every finished answer gets a "Read aloud" action beside Copy; a second
//!   click stops it.
//! - Opt-in, the focused session's answer is read when its turn finishes,
//!   once per answer.
//! - Reading stops on any key, a new turn in that session, a switch to
//!   another session, or the second click.
//! - Reply by voice (opt-in): when reading ends by itself and dictation is
//!   on, dictation starts in that session's composer. Sending stays
//!   explicit, as desktop-parakeet-v3.md requires.
//!
//! Desktop only. Codex realtime voice is separate and unchanged.

pub(crate) mod settings_card;
pub(crate) mod speaker;
pub(crate) mod text;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, Global, SharedString, Subscription, Task,
};
use serde::{Deserialize, Serialize};
use std::{rc::Rc, time::Duration};

/// `readAloud` in `ui-settings.json`, local to this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReadAloudSettings {
    /// Show "Read aloud" on finished answers.
    pub enabled: bool,
    /// Read the focused session's answer when its turn finishes.
    pub auto_read: bool,
    /// Start dictation in the session's composer when reading ends.
    pub reply_by_voice: bool,
}

/// Something that can say a text: the OS voice, or a fake in tests.
pub trait Speaker {
    fn speak(&self, text: &str) -> Result<Box<dyn Speech>, String>;
}

/// One text being spoken. Dropping it stops it.
pub trait Speech {
    /// It ended, by itself or stopped.
    fn done(&mut self) -> bool;
    fn stop(&mut self);
    /// Why the voice ended without reading to the end (a program that
    /// exited with an error), once [`Self::done`]. `None` after a stop.
    fn failure(&mut self) -> Option<String> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadAloudEvent {
    /// Reading `chat_id`'s answer reached its end (not stopped).
    Finished { chat_id: String },
}

struct Reading {
    chat_id: String,
    entry_id: SharedString,
    speech: Box<dyn Speech>,
    /// The session ran a turn when last seen: only a turn that starts
    /// after the reading did stops it, not the one already running.
    working: bool,
}

pub struct ReadAloud {
    /// Tests put a fake here; otherwise the system voice.
    speaker: Option<Rc<dyn Speaker>>,
    current: Option<Reading>,
    /// The session whose finishing answer auto-read waits for.
    armed: Option<String>,
    /// The last answer read automatically, so it is read once.
    last_auto: Option<SharedString>,
    poll: Option<Task<()>>,
    keys: Option<Subscription>,
}

impl EventEmitter<ReadAloudEvent> for ReadAloud {}

struct ReadAloudGlobal(Entity<ReadAloud>);
impl Global for ReadAloudGlobal {}

/// How often a voice that is talking is checked for its end. Nothing polls
/// while nothing is being read.
const POLL: Duration = Duration::from_millis(150);

pub fn init(cx: &mut App) {
    let entity = cx.new(|_| ReadAloud {
        speaker: None,
        current: None,
        armed: None,
        last_auto: None,
        poll: None,
        keys: None,
    });
    cx.set_global(ReadAloudGlobal(entity));
}

pub fn entity(cx: &App) -> Option<Entity<ReadAloud>> {
    cx.try_global::<ReadAloudGlobal>().map(|g| g.0.clone())
}

pub fn settings(cx: &App) -> ReadAloudSettings {
    crate::settings::current(cx).read_aloud
}

/// The computer has a voice (a fake one in tests).
pub fn voice_found(cx: &App) -> bool {
    entity(cx).is_some_and(|e| e.read(cx).speaker.is_some()) || speaker::system().is_some()
}

/// "Read aloud" is offered: it is on and there is a voice.
pub fn available(cx: &App) -> bool {
    settings(cx).enabled && voice_found(cx)
}

/// Something is being read, or auto-read waits for an answer.
pub fn active(cx: &App) -> bool {
    entity(cx).is_some_and(|e| {
        let this = e.read(cx);
        this.current.is_some() || this.armed.is_some()
    })
}

/// `entry_id` is being read now.
pub fn is_reading(entry_id: &str, cx: &App) -> bool {
    entity(cx).is_some_and(|e| {
        e.read(cx)
            .current
            .as_ref()
            .is_some_and(|r| r.entry_id.as_ref() == entry_id)
    })
}

/// The action's click: read `markdown`, or stop when it is being read.
/// `working`: `chat_id` runs a turn now (an earlier answer can be read
/// while the next turn works).
pub fn toggle(chat_id: &str, entry_id: SharedString, markdown: &str, working: bool, cx: &mut App) {
    let Some(entity) = entity(cx) else { return };
    entity.update(cx, |this, cx| {
        if this
            .current
            .as_ref()
            .is_some_and(|r| r.entry_id == entry_id)
        {
            this.stop(cx);
        } else {
            this.read(chat_id, entry_id, markdown, working, cx);
        }
    });
}

pub fn stop(cx: &mut App) {
    if let Some(entity) = entity(cx) {
        entity.update(cx, |this, cx| this.stop(cx));
    }
}

/// A turn in `chat_id` finished while it is the focused session: read its
/// answer once it settles in the transcript ([`answer_settled`]).
pub fn arm(chat_id: &str, cx: &mut App) {
    if !available(cx) || !settings(cx).auto_read {
        return;
    }
    if let Some(entity) = entity(cx) {
        entity.update(cx, |this, _| this.armed = Some(chat_id.to_owned()));
    }
}

/// The transcript of `chat_id` shows `entry_id` as its last finished
/// answer. Reads it if auto-read is waiting for this session.
pub fn answer_settled(chat_id: &str, entry_id: &SharedString, markdown: &str, cx: &mut App) {
    let Some(entity) = entity(cx) else { return };
    let due = {
        let this = entity.read(cx);
        this.armed.as_deref() == Some(chat_id) && this.last_auto.as_ref() != Some(entry_id)
    };
    if !due {
        return;
    }
    entity.update(cx, |this, cx| {
        this.armed = None;
        this.last_auto = Some(entry_id.clone());
        this.read(chat_id, entry_id.clone(), markdown, false, cx);
    });
}

/// The focused session is `selected`, and `working` sessions run a turn:
/// reading stops when its session is no longer focused or starts a new turn
/// (one that wasn't running when the reading started), and auto-read stops
/// waiting for an answer when its session is left or works again.
pub fn sessions_changed(selected: Option<&str>, working: &dyn Fn(&str) -> bool, cx: &mut App) {
    let Some(entity) = entity(cx) else { return };
    let (stop, disarm, seen) = {
        let this = entity.read(cx);
        let stop = this.current.as_ref().is_some_and(|r| {
            selected != Some(r.chat_id.as_str()) || (working(&r.chat_id) && !r.working)
        });
        let seen = this.current.as_ref().and_then(|r| {
            let now = working(&r.chat_id);
            (now != r.working).then_some(now)
        });
        let disarm = this
            .armed
            .as_deref()
            .is_some_and(|chat| selected != Some(chat) || working(chat));
        (stop, disarm, seen)
    };
    if stop || disarm || seen.is_some() {
        entity.update(cx, |this, cx| {
            if disarm {
                this.armed = None;
            }
            if stop {
                this.stop(cx);
            } else if let (Some(now), Some(reading)) = (seen, this.current.as_mut()) {
                reading.working = now;
            }
        });
    }
}

/// The transcript of `chat_id` changed its rows: its last finished answer
/// (the last row with copy text, unless that is the person's own message)
/// is offered to auto-read. Returns at once unless auto-read is waiting.
pub fn rows_settled(chat_id: Option<&str>, rows: &[crate::transcript::Row], cx: &mut App) {
    let Some(chat_id) = chat_id else { return };
    let armed = entity(cx).is_some_and(|e| e.read(cx).armed.as_deref() == Some(chat_id));
    if !armed {
        return;
    }
    // The person's last message (even one with no text to copy) ends the
    // search: an answer before it belongs to an earlier turn.
    let Some(row) = rows.iter().rev().find(|row| {
        row.copy_text.is_some() || matches!(row.kind, crate::transcript::RowKind::User { .. })
    }) else {
        return;
    };
    if matches!(row.kind, crate::transcript::RowKind::User { .. }) {
        return;
    }
    if let Some(text) = row.copy_text.clone() {
        answer_settled(chat_id, &row.entry_id, &text, cx);
    }
}

/// The "Read aloud" button for a finished answer, beside Copy. `None` when
/// read aloud is off or the computer has no voice.
/// `working`: the session runs a turn now.
pub fn action(
    chat_id: &str,
    entry_id: &SharedString,
    markdown: &SharedString,
    working: bool,
    theme: &crate::theme::Theme,
    cx: &App,
) -> Option<gpui::AnyElement> {
    use gpui::{
        InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
    };
    if !available(cx) {
        return None;
    }
    let reading = is_reading(entry_id, cx);
    let fade_key = format!("read-aloud-hover-{entry_id}");
    let (chat_id, entry, text) = (chat_id.to_owned(), entry_id.clone(), markdown.clone());
    let label = if reading {
        "Stop reading"
    } else {
        "Read aloud"
    };
    Some(
        div()
            .id(SharedString::from(format!("read-aloud-{entry_id}")))
            .size(px(crate::theme::Theme::SPACE_MD * 2.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(crate::theme::Theme::CONTROL_RADIUS))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(label)
            .bg(crate::motion::hover_blend(
                &fade_key,
                gpui::transparent_black(),
                crate::theme::ink(0.08),
            ))
            .on_hover(crate::motion::hover_listener(fade_key))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                toggle(&chat_id, entry.clone(), &text, working, cx)
            })
            .tooltip(crate::settings::widgets::text_tooltip(label))
            .child(
                crate::icons::icon(if reading {
                    crate::icons::STOP
                } else {
                    crate::icons::VOLUME_LOUD
                })
                .size(px(14.0))
                .text_color(if reading {
                    theme.accent
                } else {
                    theme.text_muted
                }),
            )
            .into_any_element(),
    )
}

impl ReadAloud {
    #[cfg(test)]
    pub fn set_speaker(&mut self, speaker: Rc<dyn Speaker>) {
        self.speaker = Some(speaker);
    }

    fn read(
        &mut self,
        chat_id: &str,
        entry_id: SharedString,
        markdown: &str,
        working: bool,
        cx: &mut Context<Self>,
    ) {
        self.stop(cx);
        let spoken = text::spoken(markdown);
        if spoken.is_empty() {
            return;
        }
        let result = match &self.speaker {
            Some(speaker) => speaker.speak(&spoken),
            None => match speaker::system() {
                Some(program) => program.speak(&spoken),
                None => return,
            },
        };
        let speech = match result {
            Ok(speech) => speech,
            Err(error) => {
                let message = crate::user_error::describe("read the answer aloud", error);
                crate::toast::error(cx, message);
                return;
            }
        };
        self.current = Some(Reading {
            chat_id: chat_id.to_owned(),
            entry_id,
            speech,
            working,
        });
        // Any key stops reading. Held only while reading.
        self.keys = Some(cx.intercept_keystrokes(|_, _, cx| stop(cx)));
        self.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let ended = this.update(cx, |this, cx| this.check(cx)).unwrap_or(true);
                if ended {
                    break;
                }
            }
        }));
        cx.notify();
        cx.refresh_windows();
    }

    /// True once nothing is being read.
    fn check(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(reading) = self.current.as_mut() else {
            return true;
        };
        if !reading.speech.done() {
            return false;
        }
        let chat_id = reading.chat_id.clone();
        let failure = reading.speech.failure();
        self.clear(cx);
        match failure {
            // Nothing was read: no reply by voice.
            Some(error) => {
                let message = crate::user_error::describe("read the answer aloud", error);
                crate::toast::error(cx, message);
            }
            None => cx.emit(ReadAloudEvent::Finished { chat_id }),
        }
        true
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(mut reading) = self.current.take() {
            reading.speech.stop();
            self.current = Some(reading);
            self.clear(cx);
        }
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.current = None;
        self.keys = None;
        self.poll = None;
        cx.notify();
        cx.refresh_windows();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub(crate) struct FakeState {
        pub spoken: Vec<String>,
        pub stopped: usize,
        pub finish: bool,
        /// The voice ends with this error instead of reading to the end.
        pub fail: Option<String>,
    }

    pub(crate) struct FakeSpeaker(pub Rc<RefCell<FakeState>>);
    struct FakeSpeech(Rc<RefCell<FakeState>>, bool);

    impl Speaker for FakeSpeaker {
        fn speak(&self, text: &str) -> Result<Box<dyn Speech>, String> {
            self.0.borrow_mut().spoken.push(text.to_owned());
            Ok(Box::new(FakeSpeech(self.0.clone(), false)))
        }
    }
    impl Speech for FakeSpeech {
        fn done(&mut self) -> bool {
            self.1 || self.0.borrow().finish
        }
        fn stop(&mut self) {
            if !self.1 {
                self.1 = true;
                self.0.borrow_mut().stopped += 1;
            }
        }
        fn failure(&mut self) -> Option<String> {
            if self.1 {
                None
            } else {
                self.0.borrow().fail.clone()
            }
        }
    }

    /// Settings with read aloud on (and `auto`), and a fake voice.
    pub(crate) fn setup(
        auto: bool,
        cx: &mut gpui::TestAppContext,
    ) -> (tempfile::TempDir, Rc<RefCell<FakeState>>) {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = crate::settings::UiSettings::default();
        settings.read_aloud = ReadAloudSettings {
            enabled: true,
            auto_read: auto,
            reply_by_voice: true,
        };
        let fake = Rc::new(RefCell::new(FakeState::default()));
        let speaker = FakeSpeaker(fake.clone());
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::dark());
            crate::settings::init(settings, dir.path(), cx);
            entity(cx)
                .unwrap()
                .update(cx, |this, _| this.set_speaker(Rc::new(speaker)));
        });
        (dir, fake)
    }

    #[gpui::test]
    fn off_by_default_and_hidden_without_the_setting(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
            assert!(!available(cx));
            assert_eq!(settings(cx), ReadAloudSettings::default());
        });
    }

    #[gpui::test]
    fn a_second_click_stops_and_another_answer_replaces(cx: &mut gpui::TestAppContext) {
        let (_dir, fake) = setup(false, cx);
        cx.update(|cx| {
            assert!(available(cx));
            toggle("chat-1", "e1".into(), "# Hi\n\nFirst answer", false, cx);
            assert!(is_reading("e1", cx));
            toggle("chat-1", "e2".into(), "Second answer", false, cx);
            assert!(!is_reading("e1", cx));
            assert!(is_reading("e2", cx));
            toggle("chat-1", "e2".into(), "Second answer", false, cx);
            assert!(!is_reading("e2", cx));
        });
        let fake = fake.borrow();
        assert_eq!(fake.spoken, ["Hi. First answer.", "Second answer."]);
        assert_eq!(fake.stopped, 2);
    }

    #[gpui::test]
    fn an_answer_of_only_code_is_not_read(cx: &mut gpui::TestAppContext) {
        let (_dir, fake) = setup(false, cx);
        cx.update(|cx| {
            toggle("chat-1", "e1".into(), "```sh\nls\n```", false, cx);
            assert!(!is_reading("e1", cx));
        });
        assert!(fake.borrow().spoken.is_empty());
    }

    #[gpui::test]
    fn auto_read_fires_once_for_the_armed_session(cx: &mut gpui::TestAppContext) {
        let (_dir, fake) = setup(true, cx);
        cx.update(|cx| {
            // Not armed: a settled answer is not read.
            answer_settled("chat-1", &"e1".into(), "Old answer", cx);
            arm("chat-1", cx);
            answer_settled("chat-2", &"e9".into(), "Other session", cx);
            answer_settled("chat-1", &"e2".into(), "New answer", cx);
            assert!(is_reading("e2", cx));
            // The same answer settling again (a re-render) is not re-read.
            arm("chat-1", cx);
            answer_settled("chat-1", &"e2".into(), "New answer", cx);
        });
        assert_eq!(fake.borrow().spoken, ["New answer."]);
    }

    fn rows(role: halterio_doc::MessageRole, id: &str, text: &str) -> Vec<crate::transcript::Row> {
        let entry = halterio_doc::SessionMessageEntry {
            id: id.into(),
            role,
            parts: vec![halterio_doc::MessagePart::Text {
                id: format!("{id}-text"),
                text: text.into(),
            }],
            created_at: 1,
            device_id: "dev".into(),
            status: Some(halterio_doc::MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        };
        crate::transcript::rows_for_entry(&entry, false, false, &mut |_, text| {
            std::sync::Arc::new(crate::markdown::parser::parse_full(text))
        })
    }

    #[gpui::test]
    fn a_finished_answer_in_the_transcript_rows_is_read_and_shows_the_action(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_dir, fake) = setup(true, cx);
        let mut answer = rows(halterio_doc::MessageRole::User, "u1", "Fix it");
        answer.extend(rows(
            halterio_doc::MessageRole::Assistant,
            "a1",
            "Fixed **it**.",
        ));
        let question = rows(halterio_doc::MessageRole::User, "u2", "Thanks");
        cx.update(|cx| {
            let last = answer.last().unwrap();
            let theme = crate::theme::Theme::dark();
            let copy = last.copy_text.clone().unwrap();
            assert!(action("chat-1", &last.entry_id, &copy, false, &theme, cx).is_some());
            arm("chat-1", cx);
            // The person's own message last: nothing to read yet.
            rows_settled(Some("chat-1"), &question, cx);
            assert!(fake.borrow().spoken.is_empty());
            rows_settled(Some("chat-1"), &answer, cx);
            assert!(is_reading("a1", cx));
            crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |s| {
                s.read_aloud.enabled = false
            });
            assert!(action("chat-1", &last.entry_id, &copy, false, &theme, cx).is_none());
        });
        assert_eq!(fake.borrow().spoken, ["Fixed it."]);
    }

    #[gpui::test]
    fn auto_read_needs_its_switch(cx: &mut gpui::TestAppContext) {
        let (_dir, fake) = setup(false, cx);
        cx.update(|cx| {
            arm("chat-1", cx);
            answer_settled("chat-1", &"e2".into(), "New answer", cx);
        });
        assert!(fake.borrow().spoken.is_empty());
    }

    #[gpui::test]
    fn a_switch_or_a_new_turn_stops_reading(cx: &mut gpui::TestAppContext) {
        let (_dir, fake) = setup(false, cx);
        cx.update(|cx| {
            toggle("chat-1", "e1".into(), "Answer", false, cx);
            sessions_changed(Some("chat-1"), &|_| false, cx);
            assert!(is_reading("e1", cx));
            sessions_changed(Some("chat-1"), &|chat| chat == "chat-1", cx);
            assert!(!is_reading("e1", cx));
            toggle("chat-1", "e1".into(), "Answer", false, cx);
            sessions_changed(Some("chat-2"), &|_| false, cx);
            assert!(!is_reading("e1", cx));
        });
        assert_eq!(fake.borrow().stopped, 2);
    }

    #[gpui::test]
    fn an_earlier_answer_read_while_the_next_turn_works_goes_on(cx: &mut gpui::TestAppContext) {
        let (_dir, fake) = setup(false, cx);
        cx.update(|cx| {
            // Clicked while the session runs a turn: that turn's updates
            // don't stop it.
            toggle("chat-1", "e1".into(), "Answer", true, cx);
            sessions_changed(Some("chat-1"), &|_| true, cx);
            sessions_changed(Some("chat-1"), &|_| true, cx);
            assert!(is_reading("e1", cx));
            // That turn ends; the next one stops the reading.
            sessions_changed(Some("chat-1"), &|_| false, cx);
            assert!(is_reading("e1", cx));
            sessions_changed(Some("chat-1"), &|_| true, cx);
            assert!(!is_reading("e1", cx));
            // Another session working doesn't matter.
            toggle("chat-1", "e1".into(), "Answer", false, cx);
            sessions_changed(Some("chat-1"), &|chat| chat == "chat-2", cx);
            assert!(is_reading("e1", cx));
        });
        assert_eq!(fake.borrow().stopped, 1);
    }

    #[gpui::test]
    fn a_voice_that_fails_shows_an_error_and_is_not_a_finish(cx: &mut gpui::TestAppContext) {
        let (_dir, fake) = setup(false, cx);
        let entity = cx.update(|cx| entity(cx).unwrap());
        let mut events = cx.events(&entity);
        cx.update(|cx| toggle("chat-1", "e1".into(), "Answer", false, cx));
        {
            let mut fake = fake.borrow_mut();
            fake.fail = Some("no audio device".into());
            fake.finish = true;
        }
        cx.executor().advance_clock(POLL * 2);
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(!is_reading("e1", cx));
            let messages = crate::toast::messages(cx);
            assert_eq!(messages.len(), 1, "{messages:?}");
            assert!(messages[0].starts_with("Couldn’t read the answer aloud"));
        });
        assert!(
            events.try_recv().is_err(),
            "no reply by voice after a failure"
        );
    }

    #[gpui::test]
    fn a_new_turn_or_a_switch_stops_auto_read_waiting(cx: &mut gpui::TestAppContext) {
        let (_dir, fake) = setup(true, cx);
        cx.update(|cx| {
            arm("chat-1", cx);
            sessions_changed(Some("chat-1"), &|_| false, cx);
            assert!(active(cx));
            // The next turn starts before this one's answer showed up: its
            // own answer is not read for the old finish.
            sessions_changed(Some("chat-1"), &|chat| chat == "chat-1", cx);
            assert!(!active(cx));
            answer_settled("chat-1", &"e3".into(), "Next answer", cx);
            arm("chat-1", cx);
            sessions_changed(Some("chat-2"), &|_| false, cx);
            assert!(!active(cx));
            answer_settled("chat-1", &"e3".into(), "Next answer", cx);
        });
        assert!(fake.borrow().spoken.is_empty());
    }

    #[gpui::test]
    fn an_earlier_turns_answer_is_not_read_for_a_message_without_text(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_dir, fake) = setup(true, cx);
        let mut transcript = rows(halterio_doc::MessageRole::Assistant, "a1", "Old answer");
        // A message of only an image has nothing to copy.
        let mut image = rows(halterio_doc::MessageRole::User, "u2", "x");
        for row in &mut image {
            row.copy_text = None;
        }
        transcript.extend(image);
        cx.update(|cx| {
            arm("chat-1", cx);
            rows_settled(Some("chat-1"), &transcript, cx);
            assert!(active(cx), "still waits for this turn’s answer");
        });
        assert!(fake.borrow().spoken.is_empty());
    }

    #[gpui::test]
    fn any_key_stops_reading(cx: &mut gpui::TestAppContext) {
        let (_dir, fake) = setup(false, cx);
        let window = cx.add_window(|_, _| gpui::Empty);
        cx.update(|cx| toggle("chat-1", "e1".into(), "Answer", false, cx));
        cx.simulate_keystrokes(window.into(), "a");
        cx.update(|cx| assert!(!is_reading("e1", cx)));
        assert_eq!(fake.borrow().stopped, 1);
    }

    #[gpui::test]
    fn the_end_of_reading_is_announced_once(cx: &mut gpui::TestAppContext) {
        let (_dir, fake) = setup(false, cx);
        let entity = cx.update(|cx| entity(cx).unwrap());
        let mut events = cx.events(&entity);
        cx.update(|cx| toggle("chat-1", "e1".into(), "Answer", false, cx));
        fake.borrow_mut().finish = true;
        cx.executor().advance_clock(POLL * 2);
        cx.run_until_parked();
        cx.update(|cx| assert!(!is_reading("e1", cx)));
        assert_eq!(
            events.try_recv().ok(),
            Some(ReadAloudEvent::Finished {
                chat_id: "chat-1".into()
            })
        );
        assert!(events.try_recv().is_err());
        // Stopping is not finishing.
        cx.update(|cx| toggle("chat-1", "e2".into(), "Answer", false, cx));
        fake.borrow_mut().finish = false;
        cx.update(stop);
        cx.executor().advance_clock(POLL * 2);
        cx.run_until_parked();
        assert!(events.try_recv().is_err());
    }
}
