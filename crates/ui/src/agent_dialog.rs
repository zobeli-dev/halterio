//! A dialog an agent made to ask the person (docs/design/agent-dialogs.md):
//! the window it is answered in. The agent sends blocks
//! (`halterio_proto::dialogs`); everything drawn here is Halterio's own, and
//! what the agent wrote is text and pictures, never run.
//!
//! It opens only when the person opens it (the card in the chat, the line
//! over the composer, the Hive page). Closing it answers nothing and keeps
//! what they filled in ([`drafts`]). Sending goes to the chat's host
//! (`ResolveDialog`), which turns it into the person's next message. Once it
//! ended, here or on another device, the same window shows what was said.

mod drafts;
pub(crate) mod line;
mod view;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Window,
};
use halterio_proto::dialogs::{Answer, Block, Decision, Dialog, DialogOutcome, Response};
use halterio_rpc::methods;

use crate::composer::{ComposerInput, ComposerInputEvent, TEXT_EDITOR_CONTEXT};
use crate::markdown::BlockTree;
use crate::markdown::render::RenderCache;
use crate::shell::HiveFace;
use crate::state::AppState;
use crate::tool_images::ToolImages;
use drafts::{Draft, DraftField};

/// The dialog to show: what the transcript has of it.
#[derive(Debug, Clone, PartialEq)]
pub struct AskedDialog {
    pub chat_id: String,
    pub dialog_id: String,
    pub dialog: Arc<Dialog>,
}

/// Where a dialog stands.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Standing {
    /// The agent waits for the answer.
    Open,
    Ended(DialogOutcome, Option<Response>),
    /// Neither: a fork's copy, or the host doesn't list it any more.
    Closed,
}

impl Standing {
    /// What to say of one that can't be answered; `None` while it can.
    pub(crate) fn ended_line(&self, name: &str) -> Option<String> {
        Some(match self {
            Standing::Open => return None,
            Standing::Ended(DialogOutcome::Answered, response) => {
                match response.as_ref().and_then(|response| response.decision) {
                    Some(Decision::Approve) => "You approved this.".into(),
                    Some(Decision::RequestChanges) => "You asked for changes.".into(),
                    None => "You answered this.".into(),
                }
            }
            Standing::Ended(DialogOutcome::Skipped, _) => "You skipped this.".into(),
            Standing::Ended(DialogOutcome::Withdrawn, _) => format!("{name} took this back."),
            Standing::Closed => "This isn’t waiting for an answer any more.".into(),
        })
    }
}

/// Where `dialog_id` of `chat_id` stands. `state` holds the chat's transcript
/// when it is the open one; the session's row says it in any case.
pub(crate) fn standing(state: &AppState, chat_id: &str, dialog_id: &str) -> Standing {
    if state.selected_chat.as_deref() == Some(chat_id)
        && let Some((outcome, response)) =
            halterio_doc::dialog::find_done(&state.transcript, dialog_id)
    {
        return Standing::Ended(outcome, response.cloned());
    }
    let open = state
        .session_for(chat_id)
        .is_some_and(|session| session.open_dialogs.iter().any(|open| open.id == dialog_id));
    if open {
        Standing::Open
    } else {
        Standing::Closed
    }
}

/// Who asks: a bug by its name and face (also in one of its other
/// conversations, H13), any other session as "Your agent".
#[derive(Debug, Clone)]
pub(crate) struct Asker {
    pub name: Option<String>,
    pub face: Option<HiveFace>,
}

impl Asker {
    pub(crate) fn of(state: &AppState, chat_id: &str) -> Self {
        let bug_id = state
            .sidebar_preferences
            .hive_threads
            .iter()
            .find(|thread| thread.session_id == chat_id)
            .map_or(chat_id, |thread| thread.bug_id.as_str());
        let Some(bug) = halterio_proto::hive::bug(&state.sidebar_preferences.hive, bug_id) else {
            return Self {
                name: None,
                face: None,
            };
        };
        let name = state
            .chats
            .iter()
            .find(|chat| chat.id == bug_id)
            .and_then(|chat| chat.title.clone())
            .filter(|name| !name.trim().is_empty());
        Self {
            name,
            face: Some(HiveFace::of(bug)),
        }
    }

    /// "Checkout", or "Your agent".
    pub(crate) fn name(&self) -> &str {
        self.name.as_deref().unwrap_or("Your agent")
    }
}

/// One question's answer as it is being filled in.
struct Field {
    id: String,
    /// `None` for a field to write in; for a choice, whether several go.
    multiple: Option<bool>,
    picks: Vec<usize>,
    /// A choice's "Something else" is picked.
    own: bool,
    input: Entity<ComposerInput>,
    /// Around the whole question: says whether the keyboard is in it.
    focus: FocusHandle,
}

impl Field {
    fn draft(&self, cx: &App) -> DraftField {
        DraftField {
            picks: self.picks.clone(),
            own: self.own,
            text: self.input.read(cx).text().to_owned(),
        }
    }

    fn answer(&self, cx: &App) -> Answer {
        let written = self.multiple.is_none() || self.own;
        Answer {
            id: self.id.clone(),
            picks: self.picks.clone(),
            text: if written {
                self.input.read(cx).text().trim().to_owned()
            } else {
                String::new()
            },
        }
    }
}

/// What is on its way to the host.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Sending {
    Answer,
    Skip,
}

pub(crate) enum DialogWindowEvent {
    /// Close it: answered, or "later".
    Close,
}

pub(crate) struct DialogWindow {
    state: Entity<AppState>,
    asked: AskedDialog,
    asker: Asker,
    /// The computer the agent runs on, which has the pictures.
    host: Option<String>,
    fields: Vec<Field>,
    comment: Entity<ComposerInput>,
    /// "Ask for changes" is open.
    changing: bool,
    standing: Standing,
    sending: Option<Sending>,
    error: Option<SharedString>,
    /// Text blocks, parsed once; `None` for the others.
    texts: Vec<Option<BlockTree>>,
    cache: Rc<RefCell<RenderCache>>,
    images: ToolImages,
    preview: Option<crate::attachments::PreviewImage>,
    preview_focus: FocusHandle,
    scroll: gpui::ScrollHandle,
    bar: crate::popover::MenuScrollbarState,
    /// Each question's place among the body's blocks.
    question_blocks: Vec<usize>,
    /// The question Send found without its answer.
    missed: Option<usize>,
    /// The keyboard goes there next.
    missed_focus_pending: bool,
    /// The question the keyboard was in last.
    keyboard_in: Option<usize>,
    focus_pending: bool,
    /// Back to the comment: it was sent empty.
    comment_focus_pending: bool,
    /// [`Self::show_answer`] did its part.
    answer_shown: bool,
    root_focus: FocusHandle,
    end_focus: FocusHandle,
    _events: Vec<Subscription>,
}

impl EventEmitter<DialogWindowEvent> for DialogWindow {}

impl Focusable for DialogWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.root_focus.clone()
    }
}

/// Heights of the fields that take several lines.
const TALL_FIELD: f32 = 96.0;

impl DialogWindow {
    pub(crate) fn new(state: Entity<AppState>, asked: AskedDialog, cx: &mut Context<Self>) -> Self {
        let draft = drafts::get(&asked.dialog_id, cx).unwrap_or_default();
        let mut events = Vec::new();
        let mut field = |placeholder: String, text: String, tall: bool, cx: &mut Context<Self>| {
            let input = cx.new(|cx| {
                if tall {
                    ComposerInput::with_context(placeholder, TEXT_EDITOR_CONTEXT, cx)
                        .with_viewport_height(TALL_FIELD)
                } else {
                    ComposerInput::new(placeholder, cx).with_single_line()
                }
                .with_tab_stop()
            });
            input.update(cx, |input, cx| input.set_text(text, cx));
            events.push(cx.subscribe(&input, |this: &mut Self, _, event, cx| {
                match event {
                    ComposerInputEvent::Edited => this.changed(cx),
                    // Enter sends a form, as anywhere. It never approves.
                    ComposerInputEvent::Submitted if !this.asked.dialog.approval => this.submit(cx),
                    ComposerInputEvent::ModifiedSubmitted => this.submit(cx),
                    _ => {}
                }
            }));
            input
        };
        let mut fields = Vec::new();
        for block in &asked.dialog.blocks {
            match block {
                Block::Choice {
                    id,
                    options,
                    multiple,
                    ..
                } => {
                    let mut kept = draft.fields.get(id).cloned().unwrap_or_default();
                    kept.picks.retain(|ix| *ix < options.len());
                    fields.push(Field {
                        id: id.clone(),
                        multiple: Some(*multiple),
                        picks: kept.picks,
                        own: kept.own,
                        input: field("Write your own answer".into(), kept.text, false, cx),
                        focus: cx.focus_handle(),
                    });
                }
                Block::Input {
                    id,
                    placeholder,
                    value,
                    multiline,
                    ..
                } => {
                    let text = draft
                        .fields
                        .get(id)
                        .map(|kept| kept.text.clone())
                        .or_else(|| value.clone())
                        .unwrap_or_default();
                    fields.push(Field {
                        id: id.clone(),
                        multiple: None,
                        picks: Vec::new(),
                        own: false,
                        input: field(
                            placeholder.clone().unwrap_or_else(|| "Your answer".into()),
                            text,
                            *multiline,
                            cx,
                        ),
                        focus: cx.focus_handle(),
                    });
                }
                _ => {}
            }
        }
        let comment = field(
            "What should change?".into(),
            draft.comment.clone(),
            true,
            cx,
        );
        // An answer from another device ends it here too.
        events.push(cx.observe(&state, |this: &mut Self, _, cx| this.follow(cx)));
        let texts = asked
            .dialog
            .blocks
            .iter()
            .map(|block| match block {
                Block::Text { text } => Some(crate::markdown::parse_full(text)),
                _ => None,
            })
            .collect();
        let (asker, host, standing) = {
            let state = state.read(cx);
            (
                Asker::of(state, &asked.chat_id),
                state
                    .chats
                    .iter()
                    .find(|chat| chat.id == asked.chat_id)
                    .map(|chat| chat.device_id.clone()),
                standing(state, &asked.chat_id, &asked.dialog_id),
            )
        };
        Self {
            state,
            asker,
            host,
            fields,
            comment,
            changing: draft.changing && asked.dialog.approval,
            standing,
            sending: None,
            error: None,
            texts,
            cache: Default::default(),
            images: Default::default(),
            preview: None,
            preview_focus: cx.focus_handle(),
            scroll: gpui::ScrollHandle::new(),
            bar: crate::popover::MenuScrollbarState::kept(),
            question_blocks: Vec::new(),
            missed: None,
            missed_focus_pending: false,
            keyboard_in: None,
            focus_pending: true,
            comment_focus_pending: false,
            answer_shown: false,
            root_focus: cx.focus_handle(),
            end_focus: cx.focus_handle(),
            asked,
            _events: events,
        }
    }

    fn open(&self) -> bool {
        self.standing == Standing::Open
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let now = standing(
            self.state.read(cx),
            &self.asked.chat_id,
            &self.asked.dialog_id,
        );
        if now != self.standing {
            if matches!(now, Standing::Ended(..)) {
                drafts::forget(&self.asked.dialog_id, cx);
            }
            self.standing = now;
            self.error = None;
            cx.notify();
        }
    }

    /// Something was filled in: keep it, and drop what was wrong with it.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.missed = None;
        if self.open() && self.sending.is_none() {
            let draft = Draft {
                fields: self
                    .fields
                    .iter()
                    .map(|field| (field.id.clone(), field.draft(cx)))
                    .collect(),
                comment: self.comment.read(cx).text().to_owned(),
                changing: self.changing,
                ..Default::default()
            };
            drafts::keep(&self.asked.dialog_id, draft, cx);
        }
        cx.notify();
    }

    pub(crate) fn pick(&mut self, field: usize, option: usize, cx: &mut Context<Self>) {
        if !self.open() || self.sending.is_some() {
            return;
        }
        let Some(field) = self.fields.get_mut(field) else {
            return;
        };
        if field.multiple == Some(true) {
            match field.picks.iter().position(|ix| *ix == option) {
                Some(at) => {
                    field.picks.remove(at);
                }
                None => {
                    field.picks.push(option);
                    field.picks.sort_unstable();
                }
            }
        } else {
            field.picks = vec![option];
            field.own = false;
        }
        self.changed(cx);
    }

    /// "Something else": their own words, with the field ready to type in.
    fn pick_own(&mut self, field: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open() || self.sending.is_some() {
            return;
        }
        let Some(field) = self.fields.get_mut(field) else {
            return;
        };
        if field.multiple == Some(true) {
            field.own = !field.own;
        } else {
            field.own = true;
            field.picks.clear();
        }
        if field.own {
            window.focus(&field.input.focus_handle(cx), cx);
        }
        self.changed(cx);
    }

    fn set_changing(&mut self, changing: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.changing = changing;
        if changing {
            window.focus(&self.comment.focus_handle(cx), cx);
            self.scroll.scroll_to_bottom();
        } else {
            window.focus(&self.root_focus, cx);
        }
        self.changed(cx);
    }

    /// The answer as it is filled in now, with `decision` for an approval.
    fn response(&self, cx: &App) -> Response {
        let decision = self.asked.dialog.approval.then_some(if self.changing {
            Decision::RequestChanges
        } else {
            Decision::Approve
        });
        Response {
            answers: self
                .fields
                .iter()
                .map(|field| field.answer(cx))
                .filter(|answer| !answer.is_empty())
                .collect(),
            decision,
            comment: if self.changing {
                self.comment.read(cx).text().trim().to_owned()
            } else {
                String::new()
            },
        }
    }

    /// What stops it from being sent as it is.
    fn problem(&self, cx: &App) -> Option<String> {
        if self.asked.dialog.has_unknown() {
            return Some(
                "It asks something this Halterio doesn’t know. Update the app to answer it.".into(),
            );
        }
        // "Something else" picked and nothing written, next to other picks.
        let empty_own = self
            .fields
            .iter()
            .any(|field| field.own && field.input.read(cx).text().trim().is_empty());
        if empty_own && !self.changing {
            return Some("Write your own answer, or pick one of the options.".into());
        }
        self.asked.dialog.problem(&self.response(cx))
    }

    /// The question [`Self::problem`] is about, if it is about one.
    fn missing(&self, cx: &App) -> Option<usize> {
        if self.changing || self.asked.dialog.has_unknown() {
            return None;
        }
        let empty_own = self
            .fields
            .iter()
            .position(|field| field.own && field.input.read(cx).text().trim().is_empty());
        empty_own.or_else(|| {
            self.asked
                .dialog
                .blocks
                .iter()
                .filter_map(Block::question)
                .zip(&self.fields)
                .position(|((_, _, optional), field)| !optional && field.answer(cx).is_empty())
        })
    }

    /// Scroll to question `at`, unless all of it shows already.
    fn reveal(&self, at: usize) {
        // Clear of the faded edges, and of the line that says what is wrong.
        const ABOVE: f32 = 24.0;
        const BELOW: f32 = 56.0;
        let Some(block) = self
            .question_blocks
            .get(at)
            .and_then(|ix| self.scroll.bounds_for_item(*ix))
        else {
            return;
        };
        let view = self.scroll.bounds();
        let mut offset = self.scroll.offset();
        let shows = block.top() + offset.y >= view.top()
            && block.bottom() + offset.y <= view.bottom() - gpui::px(BELOW);
        if !shows {
            offset.y = (view.top() + gpui::px(ABOVE) - block.top())
                .clamp(-self.scroll.max_offset().y, gpui::px(0.0));
            self.scroll.set_offset(offset);
        }
    }

    /// Tab went to another question: bring it into view.
    fn follow_keyboard(&mut self, window: &Window, cx: &mut Context<Self>) {
        let now = self
            .fields
            .iter()
            .position(|field| field.focus.contains_focused(window, cx));
        if std::mem::replace(&mut self.keyboard_in, now) != now
            && let Some(at) = now
        {
            self.reveal(at);
            cx.notify();
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.open() || self.sending.is_some() {
            return;
        }
        if let Some(problem) = self.problem(cx) {
            self.error = Some(problem.into());
            self.comment_focus_pending =
                self.changing && self.comment.read(cx).text().trim().is_empty();
            self.missed = self.missing(cx);
            self.missed_focus_pending = self.missed.is_some();
            if let Some(at) = self.missed {
                self.reveal(at);
            }
            cx.notify();
            return;
        }
        let response = self.response(cx);
        self.resolve(
            Sending::Answer,
            serde_json::json!({ "response": response }),
            cx,
        );
    }

    fn skip(&mut self, cx: &mut Context<Self>) {
        if self.open() && self.sending.is_none() {
            self.resolve(Sending::Skip, serde_json::json!({ "skip": true }), cx);
        }
    }

    fn resolve(&mut self, sending: Sending, mut params: serde_json::Value, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            self.error = Some(crate::user_error::engine_unavailable(state).into());
            cx.notify();
            return;
        };
        params["chatId"] = self.asked.chat_id.clone().into();
        params["dialogId"] = self.asked.dialog_id.clone().into();
        if let Some(host) = &self.host {
            params["targetDeviceId"] = host.clone().into();
        }
        self.sending = Some(sending);
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let sent = engine.client().call(methods::RESOLVE_DIALOG, params).await;
            this.update(cx, |this, cx| {
                this.sending = None;
                match sent {
                    Ok(_) => {
                        drafts::forget(&this.asked.dialog_id, cx);
                        cx.emit(DialogWindowEvent::Close);
                    }
                    Err(error) => {
                        let action = match sending {
                            Sending::Answer => "send your answer",
                            Sending::Skip => "skip it",
                        };
                        this.error = Some(crate::user_error::rpc(action, &error).into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Escape: the enlarged picture first, then the dialog.
    pub(crate) fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.preview.take().is_none() {
            cx.emit(DialogWindowEvent::Close);
        }
        cx.notify();
    }

    /// Once it ended, the fields show what was answered, wherever that was.
    fn show_answer(&mut self, cx: &mut Context<Self>) {
        let Standing::Ended(_, response) = &self.standing else {
            return;
        };
        if std::mem::replace(&mut self.answer_shown, true) {
            return;
        }
        let response = response.clone().unwrap_or_default();
        for field in &mut self.fields {
            let answer = response.answer(&field.id).cloned().unwrap_or_default();
            field.own = field.multiple.is_some() && !answer.text.is_empty();
            field.picks = answer.picks;
            field
                .input
                .update(cx, |input, cx| input.set_text(answer.text, cx));
        }
    }

    /// Fixture hook: the first option picked, and "Ask for changes" open.
    #[cfg(feature = "agent-dialog-fixture")]
    pub(crate) fn fixture_fill(&mut self, changing: bool, cx: &mut Context<Self>) {
        if changing {
            self.changing = true;
            self.comment_focus_pending = true;
            self.scroll.scroll_to_bottom();
        } else if !self.fields.is_empty() {
            self.pick(0, 0, cx);
        }
        cx.notify();
    }

    /// Fixture hook: Send, with questions left open.
    #[cfg(feature = "agent-dialog-fixture")]
    pub(crate) fn fixture_submit(&mut self, cx: &mut Context<Self>) {
        self.submit(cx);
    }

    /// Fixture hook: the first picture at full size.
    #[cfg(feature = "agent-dialog-fixture")]
    pub(crate) fn fixture_enlarge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.asked.dialog.pictures().next().cloned();
        if let Some(picture) = first {
            self.enlarge(picture.path, picture.name.into(), window, cx);
        }
    }

    fn images_of(this: &mut Self) -> &mut ToolImages {
        &mut this.images
    }

    /// Show a picture at full size; the one drawn is a bounded copy.
    fn enlarge(
        &mut self,
        path: String,
        name: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let local = state.local_device_id.clone();
        let hosts: Vec<String> = self.host.clone().or(local.clone()).into_iter().collect();
        cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            let image = crate::transcript::viewed_images::read_full_image(
                &engine,
                &executor,
                local.as_deref(),
                &hosts,
                &path,
            )
            .await;
            this.update_in(cx, |this, window, cx| match image {
                Some(image) => {
                    this.preview =
                        Some(crate::attachments::PreviewImage::new(name, Arc::new(image)));
                    window.focus(&this.preview_focus, cx);
                    cx.notify();
                }
                None => crate::toast::error(
                    cx,
                    "Couldn’t open the image. It may have been moved or deleted.",
                ),
            })
            .ok();
        })
        .detach();
    }
}
