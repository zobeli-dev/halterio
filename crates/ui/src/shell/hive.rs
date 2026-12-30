//! The Hive (docs/design/hive.md): long-lived lead sessions at the top of the
//! sidebar, each with a bug for a face and the sessions it started (its crew)
//! nested under it. A bug is an ordinary top-level session plus one synced row
//! (`halterio_proto::hive`), so everything a session can do, a bug can.
//!
//! A bug leaves the Sessions list for the Hive: `hive_ids` is what the list,
//! its jump order and the Working shelf leave out.

mod answer;
mod away;
mod crew;
mod crew_menu;
mod dialog;
pub(super) use dialog::check_box;
mod done;
#[cfg(test)]
mod done_tests;
mod file_edit;
#[cfg(test)]
mod file_edit_tests;
mod file_view;
// H16: `@<bug>` from any session, and "Hand to a bug…".
mod handoff;
mod host_line;
pub(crate) mod face;
pub(super) mod needs;
// H19: "Needs you" as the Overview and the Hive page draw it.
mod needs_list;
#[cfg(test)]
mod needs_list_tests;
// H20: the number a bug tries to move.
mod outcome;
mod outcome_chart;
mod outcome_forms;
#[cfg(test)]
mod outcome_tests;
mod overview;
#[cfg(test)]
mod overview_tests;
mod outside;
// H21: the page behind the word "Hive".
pub(super) mod page;
#[cfg(test)]
mod page_tests;
mod paused;
// A bug's proposal of another bug opens New bug, filled in.
mod proposal;
// H18: a bug saved as a template of the person's own.
mod save_template;
#[cfg(test)]
mod save_template_tests;
mod schedule;
#[cfg(test)]
mod schedule_tests;
// H18: a template's first asks, as buttons under a new bug's first reply.
pub(crate) mod starters;
#[cfg(test)]
mod starters_tests;
// H18: a bug's switches at the end of its Overview.
mod switches;
// H19: the bug a session wears the face and name of.
pub(crate) mod speaker;
#[cfg(test)]
mod speaker_tests;
mod look_around;
mod tidy;
#[cfg(test)]
mod upkeep_tests;
#[cfg(test)]
mod tests;
// H13: a bug's other conversations.
mod threads;
#[cfg(test)]
mod threads_tests;
#[cfg(test)]
mod crew_tests;

use super::session_lanes::{ChildChatRow, child_chat_rows};
use super::side_chat_attention::{SideChatRollup, side_chat_rollup};
use super::spaces::{
    SIDEBAR_DISCLOSURE_BODY_INSET, sidebar_disclosure_header, sidebar_header_glyph,
    status_dot_color,
};
use super::*;
use halterio_proto::ChatIndicator;
use face::Face;
use halterio_proto::hive::Species;
use std::collections::{HashMap, HashSet};

pub(super) use dialog::BugDialog;

/// A bug's row: its face, its name and what its crew is doing.
const BUG_ROW_HEIGHT: f32 = 48.0;
/// One crew session under it.
const CREW_ROW_HEIGHT: f32 = 26.0;
/// A bug lists this many of its crew; the rest are one "more" row.
const CREW_SHOWN: usize = 4;
/// The face's tile in a row, and the pitch of its dots.
const FACE_PLATE: f32 = 36.0;
const FACE_PITCH: f32 = 3.0;
/// Row padding, and the gap between the face and the text: crew rows start
/// under the name.
const ROW_PAD: f32 = 6.0;
const FACE_GAP: f32 = 10.0;

#[derive(Default)]
pub(super) struct HiveState {
    /// The section is folded to its header.
    collapsed: bool,
    menu: Option<HiveMenu>,
    pub(super) dialog: Option<BugDialog>,
    /// The dialog of the last bug made on Cloud, by its session: back again
    /// when the engine asks about the first Cloud computer before making it.
    pub(super) sent_dialog: Option<(String, BugDialog)>,
    /// New bug closed unmade with something in it: it opens as it was.
    new_draft: Option<BugDialog>,
    /// "Save as template…" (H18, `save_template.rs`).
    save_template: Option<save_template::SaveTemplate>,
    overview: overview::HiveOverview,
    /// What `crew.rs` asked the engine for, in order (tests).
    #[cfg(test)]
    crew_requests: Vec<serde_json::Value>,
    /// A crew row's menu in the Overview.
    crew_menu: Option<crew_menu::CrewMenu>,
    /// New Cloud bugs, by session id, from Create until their kickoff is in
    /// their transcript: the dialog closes at once and the bug's session
    /// opens before it exists, saying what it waits on ([`PendingBug`]).
    pub(super) pending: HashMap<String, PendingBug>,
    /// "Pause the Hive" sending its ops one after another (`paused.rs`).
    pause_task: Option<gpui::Task<()>>,
    /// Answers sent from the Overview's Needs you buttons (H10, `answer.rs`).
    answered: answer::Answered,
    /// The Later menu, the put-off lines shown and their timer (H19).
    needs: needs_list::NeedsUi,
    /// Bugs' outcomes read from their hosts, and the forms that approve a
    /// measurement or set a goal (H20).
    pub(super) outcomes: outcome::Outcomes,
    /// The Hive page (H21).
    page: page::HivePage,
    /// What "New conversation" asked the engine for, in order (tests, H13).
    #[cfg(test)]
    thread_requests: Vec<serde_json::Value>,
    /// Menu items whose save is on its way, by [`in_flight_key`]: hidden
    /// until it answers (a stopped Cloud computer takes up to 90 s to
    /// start), so a second click can't save a second timer or conversation.
    in_flight: HashSet<String>,
    /// What "Look around…" asked the engine to save, in order (tests, H14).
    #[cfg(test)]
    look_around_requests: Vec<serde_json::Value>,
}

/// [`HiveState::in_flight`]'s key for `what` ("look-around",
/// "conversation") on the bug `bug_id`.
pub(super) fn in_flight_key(what: &str, bug_id: &str) -> String {
    format!("{what}:{bug_id}")
}

/// A new bug on the Cloud computer while its session is being made: the
/// computer may have to start (or be set up) and clone its project first,
/// which takes minutes.
#[derive(Debug, Clone)]
pub(super) struct PendingBug {
    pub name: String,
    pub face: face::Face,
    /// The computer it starts on: a device id, or a `CloudComputers` id for
    /// one with no engine here yet. `None`: the first one, being made.
    pub computer: Option<String>,
    /// What the computer was doing at Create: what the line says for a
    /// computer this view can't follow.
    pub boot: crate::cloud_boot::BootKind,
    /// `createChat` came back: the session is named, joins the Hive and
    /// gets its kickoff.
    pub made: bool,
}

/// What a pending bug waits on, one step after another: its computer
/// ("Starting Cloud computer…", "Setting up Cloud computer…", "Waking Cloud
/// computer…"), then its project, cloned or checked out there ("Setting up
/// project…"), then itself ("Setting up <name>…").
pub(super) fn pending_line(pending: &PendingBug, state: &AppState) -> String {
    if pending.made {
        return format!("Setting up {}…", pending.name);
    }
    let boot = match &pending.computer {
        Some(computer) => state.cloud_boot_kind(computer),
        None => Some(pending.boot),
    };
    match boot {
        Some(kind) => format!("{}…", kind.title()),
        None => "Setting up project…".to_owned(),
    }
}

impl HiveState {
    /// A menu or the dialog is up: shortcuts for the list wait.
    pub(super) fn overlay_open(&self) -> bool {
        self.menu.is_some()
            || self.dialog.is_some()
            || self.crew_menu.is_some()
            || self.save_template.is_some()
            || self.needs.menu_open()
            || self.outcomes.panel_open()
    }

    fn dialog_picks(&self) -> Option<&[dialog::Pick]> {
        self.dialog.as_ref().map(BugDialog::picks)
    }
}

#[derive(Clone)]
struct HiveMenu {
    target: HiveMenuTarget,
    position: Point<Pixels>,
}

#[derive(Clone, PartialEq)]
enum HiveMenuTarget {
    /// The header's `+`, while the open session could join.
    Add {
        open_session: String,
    },
    Bug(String),
    /// The section's header (H11: "Pause the Hive").
    Section,
}

#[derive(Clone)]
enum HiveAction {
    New,
    Adopt(String),
    Overview(String),
    Edit(String),
    Remove(String),
    /// Turn pull request news on or off for a bug (H4).
    PullRequestNews(String, bool),
    /// Pause a bug, or resume it (H11).
    Paused(String, bool),
    /// Pause every listed bug, or resume them all (H11).
    PauseHive(bool),
    /// Start another conversation with a bug (H13, `threads.rs`).
    NewConversation(String),
    /// Turn tidying a bug's notes at night on or off (H14).
    TidyNotes(String, bool),
    /// Add a bug's look-around timer (H14).
    LookAround(String),
    /// Save a bug as a template of the person's own (H18).
    SaveTemplate(String),
}

/// The bug menu's switch for pull request news (H4): what clicking it does.
pub(super) fn pull_request_news_label(on: bool) -> &'static str {
    if on {
        "Turn off pull request news"
    } else {
        "Turn on pull request news"
    }
}

/// What a bug's second line says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BugLine {
    /// "2 need you": drawn in the attention colour.
    pub attention: Option<SharedString>,
    /// The rest, muted.
    pub quiet: Option<SharedString>,
}

/// A bug's second line from its own status and its crew's. With a crew it
/// counts everyone, the bug included; alone it says what the bug is doing, or
/// shows its last message.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn bug_line(own: ChatIndicator, crew: SideChatRollup, preview: Option<&str>) -> BugLine {
    bug_line_with(own, crew, 0, preview)
}

/// [`bug_line`] with `digest` more things that need the person, from the
/// bug's digest (`needs::digest_only`). A bug that waits on the person's
/// answer itself says so first, as "Answer its question".
pub(super) fn bug_line_with(
    own: ChatIndicator,
    crew: SideChatRollup,
    digest: usize,
    preview: Option<&str>,
) -> BugLine {
    let others = crew.needs_you + digest;
    let running =
        crew.running.saturating_sub(crew.needs_you) + usize::from(own == ChatIndicator::Working);
    let need = |count: usize, more: &str| {
        if count == 1 {
            format!("1 {more}needs you")
        } else {
            format!("{count} {more}need you")
        }
    };
    if own == ChatIndicator::AwaitingInput {
        let quiet = if others > 0 {
            Some(need(others, "more "))
        } else {
            (running > 0).then(|| format!("{running} running"))
        };
        return BugLine {
            attention: Some("Answer its question".into()),
            quiet: quiet.map(Into::into),
        };
    }
    if digest > 0 {
        return BugLine {
            attention: Some(need(others, "").into()),
            quiet: (running > 0).then(|| format!("{running} running").into()),
        };
    }
    bug_line_crew(own, crew, preview)
}

fn bug_line_crew(own: ChatIndicator, crew: SideChatRollup, preview: Option<&str>) -> BugLine {
    // The kickoff Halterio sends a new bug isn't a message to show.
    let preview = || {
        preview
            .filter(|text| !halterio_proto::hive::is_kickoff(text))
            // H16: a handed-over message reads "From <session>: …".
            .map(|text| halterio_proto::hive_handoff::preview(text).unwrap_or_else(|| text.into()))
            .map(|text| crate::transcript::single_line(&text))
            .filter(|line| !line.trim().is_empty())
            .unwrap_or_else(|| "No messages yet".into())
    };
    if crew.live == 0 {
        let (attention, quiet): (Option<&str>, Option<String>) = match own {
            ChatIndicator::AwaitingInput => (Some("Needs you"), None),
            ChatIndicator::Working => (None, Some("Running".into())),
            ChatIndicator::Errored => (None, Some("Failed".into())),
            ChatIndicator::Completed => (None, Some("Done".into())),
            ChatIndicator::Idle => (None, Some(preview())),
        };
        return BugLine {
            attention: attention.map(Into::into),
            quiet: quiet.map(Into::into),
        };
    }
    let needs_you = crew.needs_you + usize::from(own == ChatIndicator::AwaitingInput);
    // The rollup's `running` counts the waiting ones too.
    let running =
        crew.running.saturating_sub(crew.needs_you) + usize::from(own == ChatIndicator::Working);
    let attention = (needs_you > 0).then(|| {
        if needs_you == 1 {
            "1 needs you".to_owned()
        } else {
            format!("{needs_you} need you")
        }
    });
    let quiet = if running > 0 {
        Some(format!("{running} running"))
    } else if attention.is_none() {
        Some(format!("{} in the crew", crew.live))
    } else {
        None
    };
    BugLine {
        attention: attention.map(Into::into),
        quiet: quiet.map(Into::into),
    }
}

/// The status a bug's face wears: its crew's need comes first.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn bug_status(own: ChatIndicator, crew: SideChatRollup) -> ChatIndicator {
    bug_status_with(own, crew, 0)
}

/// [`bug_status`] with `digest` things its digest says need the person.
pub(super) fn bug_status_with(
    own: ChatIndicator,
    crew: SideChatRollup,
    digest: usize,
) -> ChatIndicator {
    if own == ChatIndicator::AwaitingInput || crew.needs_you > 0 || digest > 0 {
        ChatIndicator::AwaitingInput
    } else if own == ChatIndicator::Working || crew.running > 0 {
        ChatIndicator::Working
    } else {
        own
    }
}

/// One bug as the section draws it.
pub(super) struct BugRow {
    pub chat_id: String,
    pub face: Face,
    pub name: SharedString,
    pub status: ChatIndicator,
    pub line: BugLine,
    pub age: SharedString,
    pub selected: bool,
    /// Its crew, the ones that need the person first; at most [`CREW_SHOWN`].
    pub crew: Vec<ChildChatRow>,
    /// How many more it has.
    pub more: usize,
    /// Its other conversations (H13), above its crew; at most
    /// `threads::THREADS_SHOWN`, the rest in `more`.
    pub threads: Vec<threads::ThreadRow>,
}

impl BugRow {
    fn height(&self) -> f32 {
        let crew = self.threads.len() + self.crew.len() + usize::from(self.more > 0);
        BUG_ROW_HEIGHT + crew as f32 * (CREW_ROW_HEIGHT + SIDEBAR_LIST_GAP)
    }
}

/// The body's height with `rows` in it.
fn hive_body_height(rows: &[BugRow]) -> f32 {
    if rows.is_empty() {
        return 0.0;
    }
    SIDEBAR_DISCLOSURE_BODY_INSET
        + rows.iter().map(BugRow::height).sum::<f32>()
        + SIDEBAR_LIST_GAP * (rows.len() - 1) as f32
}

/// The bugs the Hive lists, the oldest first, as [`Shell::hive_rows`] picks
/// them: those whose session this view knows as a top-level session, under
/// the project filter.
fn hive_listed(state: &AppState, now: DateTime<Utc>, filter: Option<&str>) -> Vec<String> {
    let listed = state.sidebar_chats(now, None);
    state
        .sidebar_preferences
        .hive
        .iter()
        .filter(|bug| {
            listed.iter().any(|(_, chat)| {
                chat.id == bug.session_id
                    && chat.is_top_level()
                    && bug_in_filter(state, bug, chat, filter)
            })
        })
        .map(|bug| bug.session_id.clone())
        .collect()
}

/// Whether `bug` shows under the project filter: when its session's project
/// or any of the other projects it lists is the filter's (any checkout of
/// that repository, as the filter matches sessions).
fn bug_in_filter(
    state: &AppState,
    bug: &halterio_proto::hive::HiveBug,
    chat: &halterio_proto::Chat,
    filter: Option<&str>,
) -> bool {
    let Some(filter) = filter else {
        return true;
    };
    let key = state
        .space_row(filter)
        .map(halterio_proto::view::project_key);
    let matches = |space_id: &str| {
        space_id == filter
            || key.as_ref().is_some_and(|key| {
                state
                    .space_row(space_id)
                    .is_some_and(|space| halterio_proto::view::project_key(space) == *key)
            })
    };
    chat.space_id.as_deref().is_some_and(matches)
        || bug.space_ids.iter().any(|space_id| matches(space_id))
}

/// A bug's name: its session's title.
pub(super) fn bug_name(chat: &halterio_proto::Chat) -> String {
    crate::transcript::single_line(chat.title.as_deref().unwrap_or("New bug"))
}

/// A bug's face and name in the middle of its empty session, over a line:
/// `working` beside the wings, else what to tell it.
fn greeting(face: Face, name: &str, working: Option<String>, theme: &Theme) -> AnyElement {
    let line: AnyElement = match working {
        Some(text) => div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(Theme::SPACE_SM))
            .child(loaders::wing_spinner_square(
                "hive-setting-up",
                2.5,
                theme.glyph,
            ))
            .child(
                div()
                    .debug_selector(|| "hive-greeting-line".into())
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(text)),
            )
            .into_any_element(),
        None => div()
            .text_size(crate::typography::ui_rems(13.0))
            .text_color(theme.text_muted)
            .child("Tell it what it’s for. The sessions it starts become its crew.")
            .into_any_element(),
    };
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(16.0))
        .child(face.plate(112.0, 9.0, None))
        .child(
            div()
                .text_size(crate::typography::ui_rems(20.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(SharedString::from(name.to_owned())),
        )
        .child(line)
        .into_any_element()
}

impl Shell {
    /// The sessions that are bugs, as far as this view knows their session.
    /// The Sessions list, its jump order and the Working shelf leave them out.
    pub(super) fn hive_ids(&self, cx: &App) -> HashSet<String> {
        let state = self.state.read(cx);
        let mut ids: HashSet<String> = state
            .sidebar_preferences
            .hive
            .iter()
            .filter(|bug| {
                state
                    .chats
                    .iter()
                    .any(|chat| chat.id == bug.session_id && chat.is_top_level())
            })
            .map(|bug| bug.session_id.clone())
            .collect();
        // H13: and the other conversations of the bugs that get a row
        // (`hive_rows`): a settled or snoozed bug's stay in the Sessions list.
        if !state.sidebar_preferences.hive_threads.is_empty() {
            let with_row: HashSet<String> = state
                .sidebar_chats(Utc::now(), None)
                .into_iter()
                .filter(|(_, chat)| chat.is_top_level() && ids.contains(&chat.id))
                .map(|(_, chat)| chat.id.clone())
                .collect();
            let threads = threads::thread_ids(state, &with_row);
            ids.extend(threads);
        }
        ids
    }

    /// The Hive under the project filter, the oldest bug first.
    pub(super) fn hive_rows(&self, cx: &App) -> Vec<BugRow> {
        self.hive_rows_in(self.settings.space_filter.as_deref(), cx)
    }

    /// The bugs that work in the project `filter`, or every one.
    fn hive_rows_in(&self, filter: Option<&str>, cx: &App) -> Vec<BugRow> {
        let state = self.state.read(cx);
        let now = Utc::now();
        // Unfiltered: a bug shows under any of its projects (`bug_in_filter`).
        let listed = state.sidebar_chats(now, None);
        let open = state.selected_chat.as_deref();
        let mut rows: Vec<BugRow> = state
            .sidebar_preferences
            .hive
            .iter()
            .filter_map(|bug| {
                let (own, chat) = listed
                    .iter()
                    .find(|(_, chat)| chat.id == bug.session_id && chat.is_top_level())?;
                if !bug_in_filter(state, bug, chat, filter) {
                    return None;
                }
                // H13: its other conversations and their crew are its own.
                let rollup = threads::rollup(state, &chat.id, now);
                let mut crew = threads::crew_union(state, &chat.id, now);
                let mut thread_rows = threads::thread_rows(state, &chat.id, now);
                let more_threads = thread_rows.len().saturating_sub(threads::THREADS_SHOWN);
                thread_rows.truncate(threads::THREADS_SHOWN);
                let digest = needs::own_needs(state, &chat.id, &crew, now);
                let more = crew.len().saturating_sub(CREW_SHOWN) + more_threads;
                crew.truncate(CREW_SHOWN);
                Some(BugRow {
                    chat_id: chat.id.clone(),
                    face: Face::of(bug),
                    name: bug_name(chat).into(),
                    status: bug_status_with(*own, rollup, digest),
                    line: paused::with_paused(
                        bug_line_with(*own, rollup, digest, chat.last_message_preview.as_deref()),
                        bug.paused.then_some(bug.held),
                    ),
                    age: format_time_ago(chat.last_message_at.unwrap_or(chat.created_at), now)
                        .into(),
                    selected: open == Some(chat.id.as_str()),
                    crew,
                    more,
                    threads: thread_rows,
                })
            })
            .collect();
        // A bug whose computer is asleep or offline says so (`away`).
        away::mark_rows(state, &mut rows, now);
        // A new Cloud bug shows at once, saying what it waits on, until its
        // own row is here.
        let mut pending: Vec<(&String, &PendingBug)> = self
            .hive
            .pending
            .iter()
            .filter(|(id, bug)| !bug.made && !rows.iter().any(|row| &row.chat_id == *id))
            .collect();
        pending.sort_by(|a, b| a.0.cmp(b.0));
        rows.extend(pending.into_iter().map(|(id, bug)| BugRow {
            chat_id: id.clone(),
            face: bug.face,
            name: bug.name.clone().into(),
            status: ChatIndicator::Working,
            line: BugLine {
                attention: None,
                quiet: Some(pending_line(bug, state).into()),
            },
            age: "now".into(),
            selected: open == Some(id.as_str()),
            crew: Vec::new(),
            more: 0,
            threads: Vec::new(),
        }));
        rows
    }

    /// Open a bug's session, and its Overview beside it the first time. A
    /// new Cloud bug's session doesn't exist yet: it stays open until its
    /// row comes (as a send's new session does), with no Overview to read.
    fn open_bug(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let unlisted = self.hive.pending.contains_key(&chat_id)
            && !self
                .state
                .read(cx)
                .chats
                .iter()
                .any(|chat| chat.id == chat_id);
        self.open_chat(chat_id.clone(), cx);
        if unlisted {
            self.state
                .update(cx, |state, cx| state.select_sent_chat(chat_id, cx));
        } else {
            self.open_hive_overview_after_switch(true, cx);
        }
    }

    /// The bugs as the Hive draws them, top to bottom, while it is open, each
    /// followed by the conversations listed under it (H13): the start of the
    /// sidebar's keyboard order (`sidebar_visible_order`), so the jump
    /// shortcuts and next/previous session reach them.
    pub(super) fn hive_keyboard_order(&self, cx: &App) -> Vec<String> {
        if self.hive.collapsed {
            return Vec::new();
        }
        let state = self.state.read(cx);
        let now = Utc::now();
        let mut order = Vec::new();
        for bug in hive_listed(state, now, self.settings.space_filter.as_deref()) {
            let threads = threads::thread_rows(state, &bug, now);
            order.push(bug);
            order.extend(
                threads
                    .into_iter()
                    .take(threads::THREADS_SHOWN)
                    .map(|thread| thread.chat_id),
            );
        }
        order
    }

    /// The open session, when it could join the Hive: a top-level session
    /// that isn't a bug yet.
    fn hive_candidate(&self, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        let chat = state.selected_chat_row()?;
        let is_bug = halterio_proto::hive::bug(&state.sidebar_preferences.hive, &chat.id).is_some()
            || threads::is_thread(state, &chat.id);
        (chat.is_top_level() && !chat.archived && !is_bug).then(|| chat.id.clone())
    }

    /// The Hive section, above the pins. Always there, so the first bug has a
    /// place to be made from.
    pub(super) fn render_hive_section(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.hive_rows(cx);
        let open = !self.hive.collapsed;
        let body_height = hive_body_height(&rows);
        let count = (!open && !rows.is_empty()).then_some(rows.len());
        let chevron = if rows.is_empty() {
            div().into_any_element()
        } else {
            self.sidebar_disclosure_chevron("hive", open, theme)
        };
        let add = div()
            .id("hive-add")
            .debug_selector(|| "hive-add".into())
            .flex_none()
            .size(px(20.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .cursor_pointer()
            .hover(|el| el.bg(theme.glass_hover()))
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                this.open_hive_add(event.position(), cx);
            }))
            .child(
                icon(icons::PLUS)
                    .size(px(14.0))
                    .text_color(sidebar_header_glyph(theme)),
            )
            .into_any_element();
        // H21: the word opens the Hive page; the rest of the header folds.
        let word = self.render_hive_word(theme, cx);
        let header =
            sidebar_disclosure_header(theme, Some(word), "".into(), count, Some(add), chevron)
                .id("hive-toggle");
        let has_rows = !rows.is_empty();
        let header = super::sidebar_a11y::disclosure_a11y(theme, header, "Hive", open)
            .debug_selector(|| "hive-toggle".into())
            .on_click(cx.listener(move |this, _, _, cx| {
                if !has_rows {
                    return;
                }
                let was_open = !this.hive.collapsed;
                this.begin_sidebar_disclosure_motion(
                    "hive",
                    if was_open { body_height } else { 0.0 },
                    if was_open { 0.0 } else { body_height },
                );
                this.hive.collapsed = was_open;
                // The disclosure owns this movement; avoid a second FLIP
                // animation on the sessions below it.
                this.sidebar_prev_order.clear();
                this.sidebar_resort.clear();
                this.sidebar_new_keys.clear();
                cx.notify();
            }))
            // H11: "Pause the Hive", once there are bugs to pause.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    if has_rows {
                        this.hive.menu = Some(HiveMenu {
                            target: HiveMenuTarget::Section,
                            position: event.position,
                        });
                        cx.notify();
                    }
                }),
            );
        let mut items: Vec<AnyElement> = Vec::new();
        // A row's chip is its place in the keyboard order (a bug's
        // conversations take places too; a bug still being made none).
        let order = self.hive_keyboard_order(cx);
        let jump = |shell: &Self, id: &str, cx: &Context<Self>| {
            order
                .iter()
                .position(|listed| listed == id)
                .and_then(|slot| shell.hive_jump_label(slot, cx))
        };
        for row in &rows {
            let label = jump(self, &row.chat_id, cx);
            items.push(self.render_bug_row(row, label, theme, cx));
            for thread in &row.threads {
                let label = jump(self, &thread.chat_id, cx);
                items.push(self.render_thread_row(thread, &row.name, label, theme, cx));
            }
            for child in &row.crew {
                items.push(self.render_crew_row(child, theme, cx));
            }
            if row.more > 0 {
                items.push(self.render_crew_more(row, theme, cx));
            }
        }
        let content = div()
            .pt(px(SIDEBAR_DISCLOSURE_BODY_INSET))
            .flex()
            .flex_col()
            .gap(px(SIDEBAR_LIST_GAP))
            .children(items)
            .into_any_element();
        let body = self.render_sidebar_disclosure_body("hive", open, body_height, content);
        div()
            .id("sidebar-hive-section")
            .debug_selector(|| "sidebar-hive-section".into())
            .flex()
            .flex_col()
            .pb(px(Theme::SPACE_XS))
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// The jump shortcut a bug's row wears while its modifier is held: the
    /// Hive's rows are the first in the keyboard order.
    fn hive_jump_label(&self, slot: usize, cx: &Context<Self>) -> Option<SharedString> {
        let shown = self.jump_hints && !self.overlay_owns_keyboard(cx) && !self.hive.collapsed;
        (shown && slot < JUMP_SLOTS)
            .then(|| self.settings.keymap.get(ShortcutId::JumpSession(slot)))
            .filter(|combo| !combo.is_empty())
            .map(|combo| badge_combo(combo).into())
    }

    fn render_bug_row(
        &self,
        row: &BugRow,
        jump: Option<SharedString>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.chat_id.clone();
        let (open_id, menu_id, selector) = (id.clone(), id.clone(), id.clone());
        let hover = theme.glass_hover();
        let subline = theme.text_faint;
        let plate = row
            .face
            .plate(FACE_PLATE, FACE_PITCH, None)
            .relative()
            .when(row.status != ChatIndicator::Idle, |plate| {
                plate.child(
                    div()
                        .absolute()
                        .right(px(-2.0))
                        .bottom(px(-2.0))
                        .size(px(8.0))
                        .rounded_full()
                        .bg(status_dot_color(row.status, theme).opacity(1.0)),
                )
            });
        let line = div()
            .flex()
            .flex_row()
            .gap(px(4.0))
            .text_size(crate::typography::ui_rems(12.0))
            .line_height(px(16.0))
            .when_some(row.line.attention.clone(), |line, text| {
                line.child(div().flex_none().text_color(theme.accent).child(text))
            })
            .when(
                row.line.attention.is_some() && row.line.quiet.is_some(),
                |line| line.child(div().flex_none().text_color(subline).child("·")),
            )
            .when_some(row.line.quiet.clone(), |line, text| {
                line.child(div().text_color(subline).child(text))
            });
        let line = away::with_tooltip(self.state.read(cx), &id, line);
        let row = div()
            .id(SharedString::from(format!("hive-bug-{id}")))
            .debug_selector(move || format!("hive-bug-{selector}"))
            .h(px(BUG_ROW_HEIGHT))
            .px(px(ROW_PAD))
            .gap(px(FACE_GAP))
            .flex()
            .flex_row()
            .items_center()
            .rounded(px(8.0))
            .cursor_pointer()
            .map(|el| {
                if row.selected {
                    el.bg(crate::theme::glass_selected_bg())
                } else {
                    el.hover(move |el| el.bg(hover))
                }
            })
            .child(plate)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(sidebar_faded_label(
                                format!("hive-bug-name-{id}").into(),
                                true,
                                div()
                                    .text_size(crate::typography::ui_rems(13.0))
                                    .line_height(px(17.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text.opacity(if row.selected {
                                        1.0
                                    } else {
                                        0.8
                                    }))
                                    .child(row.name.clone()),
                            ))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(crate::typography::ui_rems(11.0))
                                    .text_color(subline)
                                    .when(jump.is_some(), |el| {
                                        el.font_family(crate::popover::KEY_GLYPH_FONT)
                                    })
                                    .child(jump.unwrap_or_else(|| row.age.clone())),
                            ),
                    )
                    .child(sidebar_faded_label(
                        format!("hive-bug-line-{id}").into(),
                        false,
                        line,
                    )),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_bug(open_id.clone(), cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.hive.menu = Some(HiveMenu {
                        target: HiveMenuTarget::Bug(menu_id.clone()),
                        position: event.position,
                    });
                    cx.notify();
                }),
            );
        self.crew_drop_target(row, &id, theme, cx)
            .into_any_element()
    }

    /// One crew session: its status, its title, and what it is doing or when
    /// it last did something. It opens beside its bug.
    fn render_crew_row(
        &self,
        row: &ChildChatRow,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.chat_id.clone();
        let (open_id, menu_id, selector) = (id.clone(), id.clone(), id.clone());
        let hover = theme.glass_hover();
        let color = status_dot_color(row.status, theme);
        let word = match row.status {
            ChatIndicator::Working => Some("Running"),
            ChatIndicator::AwaitingInput => Some("Needs you"),
            ChatIndicator::Errored => Some("Failed"),
            ChatIndicator::Completed => Some("Done"),
            ChatIndicator::Idle => None,
        };
        let trailing = match word {
            Some(word) => div().text_color(color.opacity(1.0)).child(word),
            None => div()
                .text_color(theme.text_faint)
                .child(row.time_ago.clone()),
        };
        div()
            .id(SharedString::from(format!("hive-crew-{id}")))
            .debug_selector(move || format!("hive-crew-{selector}"))
            .h(px(CREW_ROW_HEIGHT))
            .pl(px(ROW_PAD + FACE_PLATE + FACE_GAP))
            .pr(px(ROW_PAD))
            .gap(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(move |el| el.bg(hover))
            .child(div().flex_none().size(px(6.0)).rounded_full().bg(color))
            .child(sidebar_faded_label(
                format!("hive-crew-title-{id}").into(),
                true,
                div()
                    .text_size(crate::typography::ui_rems(12.0))
                    .line_height(px(16.0))
                    .text_color(theme.text.opacity(0.7))
                    .child(row.title.clone()),
            ))
            .child(
                trailing
                    .flex_none()
                    .text_size(crate::typography::ui_rems(11.0)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_chat_for_attention(open_id.clone(), cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                // The same menu as the crew row in the bug's Overview.
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_crew_menu(menu_id.clone(), event.position, cx);
                }),
            )
            .into_any_element()
    }

    /// "3 more": the rest of a bug's crew, behind the bug itself.
    fn render_crew_more(&self, row: &BugRow, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open_id = row.chat_id.clone();
        let hover = theme.glass_hover();
        div()
            .id(SharedString::from(format!(
                "hive-crew-more-{}",
                row.chat_id
            )))
            .h(px(CREW_ROW_HEIGHT))
            .pl(px(ROW_PAD + FACE_PLATE + FACE_GAP))
            .pr(px(ROW_PAD))
            .flex()
            .flex_row()
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(move |el| el.bg(hover))
            .text_size(crate::typography::ui_rems(12.0))
            .text_color(theme.text_faint)
            .child(SharedString::from(format!("{} more", row.more)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_chat(open_id.clone(), cx);
            }))
            .into_any_element()
    }

    /// The header's `+`: a new bug, or a choice when the open session could
    /// join instead.
    fn open_hive_add(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        match self.hive_candidate(cx) {
            Some(open_session) => {
                self.hive.menu = Some(HiveMenu {
                    target: HiveMenuTarget::Add { open_session },
                    position,
                });
            }
            None => self.open_new_bug(cx),
        }
        cx.notify();
    }

    fn run_hive_action(&mut self, action: HiveAction, cx: &mut Context<Self>) {
        self.hive.menu = None;
        match action {
            HiveAction::New => self.open_new_bug(cx),
            HiveAction::Adopt(chat_id) => self.open_adopt_bug(chat_id, cx),
            HiveAction::Overview(chat_id) => {
                self.open_chat(chat_id, cx);
                self.open_hive_overview_after_switch(false, cx);
            }
            HiveAction::Edit(chat_id) => self.open_edit_bug(chat_id, cx),
            HiveAction::Remove(chat_id) => {
                self.mutate(
                    serde_json::json!({ "op": "removeHiveBug", "chatId": chat_id }),
                    cx,
                );
            }
            HiveAction::PullRequestNews(chat_id, on) => {
                self.send_hive_switch(
                    serde_json::json!({
                        "op": "setHivePullRequestNews", "chatId": chat_id, "on": on,
                    }),
                    cx,
                );
            }
            HiveAction::Paused(chat_id, paused) => self.set_bug_paused(&chat_id, paused, cx),
            HiveAction::PauseHive(paused) => self.pause_hive(paused, cx),
            HiveAction::NewConversation(chat_id) => self.new_conversation(chat_id, cx),
            HiveAction::TidyNotes(chat_id, on) => {
                self.send_hive_switch(
                    serde_json::json!({ "op": "setHiveTidyNotes", "chatId": chat_id, "on": on }),
                    cx,
                );
            }
            HiveAction::LookAround(chat_id) => self.add_look_around(chat_id, cx),
            HiveAction::SaveTemplate(chat_id) => self.open_save_template(chat_id, cx),
        }
        cx.notify();
    }

    /// Send one of a bug's switches (pull request news, pause, the notes
    /// tidy-up) in a task of its own. The engine tells the bug's host first,
    /// and a stopped Cloud computer takes up to 90 s to start: in
    /// `Shell::mutate`'s one task, the next sidebar change would drop the
    /// call and the error it should show.
    pub(super) fn send_hive_switch(&mut self, params: serde_json::Value, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            cx.notify();
            return;
        };
        let action = crate::user_error::sidebar_action(&params);
        cx.spawn(async move |this, cx| {
            if let Err(err) = engine.client().call(methods::MUTATE, params).await {
                this.update(cx, |shell, cx| {
                    let message = crate::user_error::rpc(action, &err);
                    shell.show_notice(crate::toast::ToastKind::Error, message, cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Escape: close the Hive's menu, else the dialog's projects menu, else
    /// the dialog. False when none was up.
    pub(super) fn close_hive_overlay(&mut self, cx: &mut Context<Self>) -> bool {
        if self.hive.menu.take().is_some()
            || self.hive.crew_menu.take().is_some()
            || self.hive.needs.close_menu()
            || self.close_outcome_panel(cx)
        {
            cx.notify();
            return true;
        }
        self.close_save_template(cx) || self.close_bug_dialog_layer(cx)
    }

    pub(super) fn render_hive_overlays(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let mut overlays = Vec::new();
        if let Some(menu) = self.hive.menu.clone() {
            let items: Vec<(&'static str, HiveAction)> = match &menu.target {
                HiveMenuTarget::Add { open_session } => vec![
                    ("New bug…", HiveAction::New),
                    ("Add this session", HiveAction::Adopt(open_session.clone())),
                ],
                HiveMenuTarget::Bug(chat_id) => {
                    // H4: whether its crew's pull requests wake it.
                    let news = halterio_proto::hive::bug(
                        &self.state.read(cx).sidebar_preferences.hive,
                        chat_id,
                    )
                    .is_none_or(|bug| bug.pull_request_news);
                    // H11: pause it, or resume it.
                    let is_paused = paused::bug_paused(self.state.read(cx), chat_id);
                    // H14: upkeep, both off until the person asks.
                    let tidy_on = halterio_proto::hive::bug(
                        &self.state.read(cx).sidebar_preferences.hive,
                        chat_id,
                    )
                    .is_some_and(|bug| bug.tidy_notes);
                    let look_around = self.look_around_offer(chat_id, cx).is_some();
                    let mut items = vec![("Overview", HiveAction::Overview(chat_id.clone()))];
                    // H13: where its host keeps conversations.
                    if threads::can_start(self.state.read(cx), chat_id)
                        && !self
                            .hive
                            .in_flight
                            .contains(&in_flight_key(threads::CONVERSATION, chat_id))
                    {
                        items.push((
                            halterio_proto::hive::NEW_CONVERSATION,
                            HiveAction::NewConversation(chat_id.clone()),
                        ));
                    }
                    items.extend([
                        ("Edit…", HiveAction::Edit(chat_id.clone())),
                        (
                            pull_request_news_label(news),
                            HiveAction::PullRequestNews(chat_id.clone(), !news),
                        ),
                        (
                            paused::pause_label(is_paused),
                            HiveAction::Paused(chat_id.clone(), !is_paused),
                        ),
                        (
                            tidy::tidy_label(tidy_on),
                            HiveAction::TidyNotes(chat_id.clone(), !tidy_on),
                        ),
                    ]);
                    if look_around {
                        items.push((
                            look_around::LOOK_AROUND_LABEL,
                            HiveAction::LookAround(chat_id.clone()),
                        ));
                    }
                    if save_template::offered(self.state.read(cx)) {
                        items.push((
                            save_template::SAVE_LABEL,
                            HiveAction::SaveTemplate(chat_id.clone()),
                        ));
                    }
                    items.push(("Take out of the Hive", HiveAction::Remove(chat_id.clone())));
                    items
                }
                HiveMenuTarget::Section => {
                    let running = self.hive_any_running(cx);
                    vec![(
                        paused::pause_hive_label(running),
                        HiveAction::PauseHive(running),
                    )]
                }
            };
            let mut card = popover::popover_card(&theme)
                // H14: wide enough for "Look around on weekday mornings…".
                .w(px(240.0))
                .flex()
                .flex_col()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.hive.menu = None;
                    cx.notify();
                }));
            for (ix, (label, action)) in items.into_iter().enumerate() {
                card = card.child(
                    popover::menu_row_nav(&theme, false, false, format!("hive-menu-{ix}"))
                        .id(("hive-menu", ix))
                        .debug_selector(move || format!("hive-menu-{ix}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run_hive_action(action.clone(), cx);
                            cx.stop_propagation();
                        }))
                        .child(label),
                );
            }
            overlays.push(popover::menu_at(
                "hive-menu",
                menu.position,
                card.into_any_element(),
                None,
            ));
        }
        overlays.extend(self.render_crew_menu(cx));
        overlays.extend(self.render_later_menu(cx));
        overlays.extend(self.render_outcome_panel(viewport, cx));
        overlays.extend(self.render_bug_dialog(viewport, window, cx));
        overlays.extend(self.render_save_template(viewport, window, cx));
        overlays
    }

    /// A bug's face and name over its session while there is nothing in it
    /// to read: before any message, and while its first turn (the kickoff
    /// Halterio sent it, which the transcript hides) hasn't said anything yet.
    pub(super) fn render_hive_greeting(&self, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let chat_id = state.selected_chat.as_deref()?;
        let chat = state.chats.iter().find(|chat| chat.id == chat_id);
        // A new Cloud bug, before its session exists or says anything: what
        // it waits on, step by step, up to its own "Setting up".
        if let Some(pending) = self.hive.pending.get(chat_id)
            && state.transcript.is_empty()
            && chat.is_none_or(|chat| {
                chat.last_message_at.is_none() && chat.last_message_preview.is_none()
            })
        {
            return Some(greeting(
                pending.face,
                &pending.name,
                Some(pending_line(pending, state)),
                theme,
            ));
        }
        let chat = chat?;
        // H13: one of a bug's other conversations, empty.
        if let Some(greeting) = self.render_thread_greeting(chat, theme, cx) {
            return Some(greeting);
        }
        let bug = halterio_proto::hive::bug(&state.sidebar_preferences.hive, &chat.id)?;
        let is_kickoff = |entry: &halterio_doc::SessionMessageEntry| {
            entry.role == halterio_doc::MessageRole::User
                && entry.parts.iter().any(|part| {
                    matches!(part, halterio_doc::MessagePart::Text { text, .. }
                        if halterio_proto::hive::is_kickoff(text))
                })
        };
        let setting_up = !state.transcript.is_empty() && state.transcript.iter().all(is_kickoff);
        let untouched = state.transcript.is_empty()
            && chat.last_message_at.is_none()
            && chat.last_message_preview.is_none()
            && state.display_status_for(chat, Utc::now()) == ChatIndicator::Idle;
        if !setting_up && !untouched {
            return None;
        }
        let name = bug_name(chat);
        let working = setting_up.then(|| format!("Setting up {name}…"));
        Some(greeting(Face::of(bug), &name, working, theme))
    }

    /// Fixture hook: a new Cloud bug, `name`, opened while its Cloud
    /// computer starts (`made`: while it sets itself up).
    pub fn fixture_pending_bug(&mut self, name: String, made: bool, cx: &mut Context<Self>) {
        let chat_id = "hive-pending".to_string();
        self.hive.pending.insert(
            chat_id.clone(),
            PendingBug {
                name,
                face: Species::Dragonfly.into(),
                computer: None,
                boot: crate::cloud_boot::BootKind::Starting,
                made,
            },
        );
        self.open_bug(chat_id, cx);
    }

    /// Fixture hook: fold the Hive to its header.
    pub fn fixture_collapse_hive(&mut self, cx: &mut Context<Self>) {
        self.hive.collapsed = true;
        cx.notify();
    }

    /// Fixture hook: `chat_id`'s right-click menu, as if opened on its row.
    pub fn fixture_open_bug_menu(&mut self, chat_id: String, cx: &mut Context<Self>) {
        self.hive.menu = Some(HiveMenu {
            target: HiveMenuTarget::Bug(chat_id),
            position: gpui::point(px(120.0), px(120.0)),
        });
        cx.notify();
    }

    /// Fixture hook: the jump shortcuts' chips, as while their modifier is
    /// held: the Hive's rows wear the first ones.
    pub fn fixture_hive_jump_hints(&mut self, cx: &mut Context<Self>) {
        self.set_jump_hints(true, cx);
    }

    /// Fixture hook: the sidebar filtered to `space_id`.
    pub fn fixture_hive_filter(&mut self, space_id: String, cx: &mut Context<Self>) {
        self.set_space_filter(Some(space_id), cx);
    }

    /// Fixture hook: the New bug dialog, or the one that edits `chat_id`.
    pub fn fixture_open_bug_dialog(&mut self, chat_id: Option<String>, cx: &mut Context<Self>) {
        match chat_id {
            Some(chat_id) => self.open_edit_bug(chat_id, cx),
            None => self.open_new_bug(cx),
        }
    }

    /// Fixture hook: the New bug dialog with its projects menu open, and with
    /// `multiple` every project ticked.
    pub fn fixture_open_bug_projects(&mut self, multiple: bool, cx: &mut Context<Self>) {
        self.open_new_bug(cx);
        if multiple {
            self.set_bug_multiple(true, cx);
            let state = self.state.read(cx);
            let mut rows = dialog::project_rows(state);
            rows.extend(dialog::repo_rows(state, "").into_iter().take(1));
            for row in rows {
                let ticked = self
                    .hive
                    .dialog_picks()
                    .is_some_and(|picks| picks.contains(&row.pick));
                if !ticked {
                    self.pick_bug_project(row.pick, cx);
                }
            }
        }
        self.set_bug_menu_open(true, cx);
    }
}
