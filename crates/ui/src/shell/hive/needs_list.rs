//! "Needs you" as it is drawn (H19, docs/design/hive.md §6): one block for a
//! bug's Overview and for the Hive page (`page.rs`). What the bug's outcome
//! asks comes first (`outcome.rs`), then its digest's lines, then the crew
//! that waits or failed (`needs::merged_needs`).
//!
//! A digest line can be answered (`answer.rs`), opened on the pull request it
//! names, or left for later: put off with the inbox's own snooze presets, or
//! let go until the bug says it in other words. A line put off isn't listed
//! or counted; the block ends with how many there are, and unfolds them. It
//! comes back by itself: the shell sets one timer for the soonest one
//! ([`Shell::schedule_need_wake`]).

use super::*;
use crate::settings::widgets;
use crate::shell::sidebar_snooze::{local_ms, snooze_presets, wake_label};
use halterio_proto::hive::{HiveNeeds, need_key, need_line, need_pull_url};

/// The Later menu's last row.
pub(super) const LET_GO: &str = "Let it go";
/// The face beside a line on the Hive page.
const PAGE_FACE: f32 = 28.0;
const PAGE_FACE_PITCH: f32 = 2.6;

/// Where the block is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// In a bug's own Overview: a dot leads each line.
    Overview,
    /// Among every bug's: its face leads the line, its name follows it.
    Page,
}

impl Place {
    /// What tells a line's controls apart from every other line's on screen.
    fn slot(self, bug: &str, ix: usize) -> String {
        match self {
            Self::Overview => ix.to_string(),
            Self::Page => format!("{bug}-{ix}"),
        }
    }

    fn row_id(self, slot: &str) -> String {
        match self {
            Self::Overview => format!("hive-overview-need-{slot}"),
            Self::Page => format!("hive-page-need-{slot}"),
        }
    }
}

/// Which list's put-off lines are unfolded: a bug's Overview, or the page.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Fold {
    Bug(String),
    Page,
}

/// One digest line, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    /// As the bug's row has it.
    pub item: String,
    pub text: SharedString,
    pub choices: Vec<SharedString>,
    pub suggested: Option<usize>,
    /// The crew session it names.
    pub crew: Option<String>,
    /// The conversation that listed it (H13), when it isn't the bug itself.
    pub thread: Option<String>,
    /// The pull request it names.
    pub pull: Option<String>,
}

/// A digest line put off, or let go.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PutOff {
    pub bug: String,
    pub item: String,
    pub text: SharedString,
    /// `None`: let go.
    pub until_ms: Option<i64>,
}

/// What one bug asks the person for, but its outcome.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct BugNeeds {
    pub lines: Vec<Line>,
    pub crew: Vec<ChildChatRow>,
    pub put_off: Vec<PutOff>,
    /// When the bug last rewrote its lines.
    pub updated_at: Option<DateTime<Utc>>,
}

impl BugNeeds {
    pub(super) fn len(&self) -> usize {
        self.lines.len() + self.crew.len()
    }
}

/// The addresses of the pull requests linked to `bug_id`'s session, its
/// conversations and every crew session of theirs, settled ones too.
fn linked_pulls<'a>(state: &'a AppState, bug_id: &str) -> Vec<&'a str> {
    let mut leads = vec![bug_id.to_owned()];
    leads.extend(threads::bug_threads(state, bug_id).iter().map(|chat| chat.id.clone()));
    let crew = state.chats.iter().filter(|chat| {
        chat.parent_chat_id
            .as_ref()
            .is_some_and(|parent| leads.contains(parent))
    });
    leads
        .iter()
        .map(String::as_str)
        .chain(crew.map(|chat| chat.id.as_str()))
        .flat_map(|chat_id| state.session_pull_requests(chat_id))
        .map(|link| link.url.as_str())
        .collect()
}

/// `bug_id`'s lines and its crew's needs as they stand at `now`.
pub(super) fn bug_needs(
    state: &AppState,
    bug_id: &str,
    crew: &[ChildChatRow],
    now: DateTime<Utc>,
) -> BugNeeds {
    let now_ms = now.timestamp_millis();
    let row: Option<&HiveNeeds> = state
        .sidebar_preferences
        .hive_needs
        .iter()
        .find(|needs| needs.session_id == bug_id);
    let from = threads::needs_from(state, bug_id);
    let mut open: Vec<(String, Option<String>)> = Vec::new();
    let mut put_off = Vec::new();
    for (item, thread) in row.iter().flat_map(|row| &row.items).zip(from) {
        if row.is_some_and(|row| row.is_hidden(item, now_ms)) {
            let wanted = need_key(item);
            put_off.push(PutOff {
                bug: bug_id.to_owned(),
                item: item.clone(),
                text: need_line(item).text.into(),
                until_ms: row
                    .and_then(|row| row.snoozed.iter().find(|snooze| snooze.item == wanted))
                    .and_then(|snooze| snooze.until_ms),
            });
        } else {
            open.push((item.clone(), thread));
        }
    }
    let items: Vec<String> = open.iter().map(|(item, _)| item.clone()).collect();
    let linked = if items.is_empty() {
        Vec::new()
    } else {
        linked_pulls(state, bug_id)
    };
    let mut needs = BugNeeds {
        put_off,
        updated_at: row.map(|row| row.updated_at),
        ..Default::default()
    };
    let mut listed = open.into_iter();
    for need in needs::merged_needs(&items, crew) {
        match need {
            needs::Need::Crew(row) => needs.crew.push(row),
            needs::Need::Digest { text, choices, crew } => {
                // The digest's lines come first, in their order.
                let Some((item, thread)) = listed.next() else {
                    continue;
                };
                needs.lines.push(Line {
                    suggested: need_line(&item).suggested,
                    pull: need_pull_url(&text, linked.iter().copied()),
                    item,
                    text,
                    choices,
                    crew,
                    thread,
                });
            }
        }
    }
    needs
}

/// "2 put off", or "2 let go" when nothing of it comes back by itself.
fn put_off_label(put_off: &[PutOff]) -> String {
    let gone = put_off.iter().all(|line| line.until_ms.is_none());
    format!(
        "{} {}",
        put_off.len(),
        if gone { "let go" } else { "put off" }
    )
}

/// The menu under a line's "Later".
#[derive(Clone)]
struct LaterMenu {
    bug: String,
    item: String,
    position: Point<Pixels>,
}

#[derive(Default)]
pub(super) struct NeedsUi {
    later: Option<LaterMenu>,
    /// Lists showing what was put off.
    unfolded: HashSet<Fold>,
    /// The soonest return this shell waits for, and its timer.
    wake: Option<(i64, gpui::Task<()>)>,
    /// What was asked of the engine, in order (tests).
    #[cfg(test)]
    pub requests: Vec<serde_json::Value>,
}

impl NeedsUi {
    pub(super) fn menu_open(&self) -> bool {
        self.later.is_some()
    }

    pub(super) fn close_menu(&mut self) -> bool {
        self.later.take().is_some()
    }

    #[cfg(test)]
    pub(super) fn wakes_at(&self) -> Option<i64> {
        self.wake.as_ref().map(|(at, _)| *at)
    }
}

/// What leads a line and what follows its words.
pub(super) struct NeedFrame {
    pub place: Place,
    /// Its bug: the face, and on the page the name after it.
    pub face: Face,
    pub name: SharedString,
    /// How long ago it was said ("9m"), on the page.
    pub age: Option<SharedString>,
}

impl NeedFrame {
    fn lead(&self, theme: &Theme) -> AnyElement {
        match self.place {
            Place::Overview => div()
                .flex_none()
                .mt(px(6.0))
                .size(px(7.0))
                .rounded_full()
                .bg(status_dot_color(ChatIndicator::AwaitingInput, theme).opacity(1.0))
                .into_any_element(),
            Place::Page => self
                .face
                .plate(PAGE_FACE, PAGE_FACE_PITCH, None)
                .into_any_element(),
        }
    }

    /// Where a line is from: "in “Release notes”" when one of the bug's
    /// conversations listed it, and on the page its bug and how long ago:
    /// "Checkout · 9m · in “Release notes”".
    fn origin(&self, thread: Option<&str>, theme: &Theme) -> Option<AnyElement> {
        let page = self.place == Place::Page;
        let line = page
            .then(|| self.name.to_string())
            .into_iter()
            .chain(self.age.as_ref().filter(|_| page).map(ToString::to_string))
            .chain(thread.map(|title| {
                let words = halterio_proto::hive::in_conversation(title);
                words.trim_start_matches("· ").to_owned()
            }))
            .collect::<Vec<_>>()
            .join(" · ");
        (!line.is_empty()).then(|| {
            div()
                .min_w_0()
                .truncate()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_faint)
                .child(SharedString::from(line))
                .into_any_element()
        })
    }

    /// One line of the list: what leads it, its words, where it is from
    /// (`thread`: the conversation that listed it), a `note` and its
    /// buttons. `whole` shows all of its words.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn row(
        &self,
        id: String,
        text: SharedString,
        whole: bool,
        thread: Option<&str>,
        note: Option<AnyElement>,
        buttons: Option<AnyElement>,
        trailing: Option<AnyElement>,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let selector = id.clone();
        div()
            .id(SharedString::from(id))
            .debug_selector(move || selector)
            // Its buttons make it taller: the scrolling column mustn't
            // squeeze it onto the next line.
            .flex_none()
            .min_h(px(32.0))
            .px(px(8.0))
            .py(px(7.0))
            .gap(px(10.0))
            .flex()
            .flex_row()
            .items_start()
            .rounded(px(8.0))
            .child(self.lead(theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .line_height(px(18.0))
                            .text_color(theme.text.opacity(0.9))
                            .when(!whole, |el| el.line_clamp(3))
                            .child(text),
                    )
                    .children(self.origin(thread, theme))
                    .children(note)
                    .children(buttons),
            )
            .children(trailing)
    }
}

impl Shell {
    /// Whether lines can be put off here: this app's engine knows how.
    fn can_put_off(&self, cx: &App) -> bool {
        self.state.read(cx).engine().is_none_or(|engine| {
            engine
                .engine_info()
                .supports(halterio_proto::capabilities::HIVE_OUTCOMES_V1)
        })
    }

    /// The quiet "Later" beside a line's other buttons, or at its end.
    fn render_later_button(
        &self,
        slot: &str,
        bug: &str,
        line: &Line,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.can_put_off(cx) {
            return None;
        }
        let id = format!("hive-need-{slot}-later");
        let (bug, item) = (bug.to_owned(), line.item.clone());
        Some(
            widgets::action_button(theme, widgets::ActionTone::Quiet)
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id)
                .aria_label(SharedString::from(format!("Later: {}", line.text)))
                .flex_none()
                .min_h(px(26.0))
                .py(px(3.0))
                .px(px(8.0))
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.hive.needs.later = Some(LaterMenu {
                        bug: bug.clone(),
                        item: item.clone(),
                        position: event.position(),
                    });
                    cx.notify();
                }))
                .child("Later")
                .into_any_element(),
        )
    }

    fn render_pull_button(slot: &str, url: String, theme: &Theme) -> AnyElement {
        let id = format!("hive-need-{slot}-pull");
        widgets::action_button(theme, widgets::ActionTone::Filled)
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .aria_label("Open pull request")
            .flex_none()
            .min_h(px(26.0))
            .py(px(3.0))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.open_url(&url);
            })
            .child("Open pull request")
            .into_any_element()
    }

    /// One digest line with its buttons. It opens what it is about: the
    /// conversation that listed it, the crew session it names, else (on the
    /// page) its bug.
    pub(super) fn render_need_line(
        &self,
        ix: usize,
        bug: &str,
        line: &Line,
        frame: &NeedFrame,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = frame.place.slot(bug, ix);
        let later = self.render_later_button(&slot, bug, line, theme, cx);
        let pull = line
            .pull
            .clone()
            .map(|url| Self::render_pull_button(&slot, url, theme));
        // With other buttons, "Later" ends their row; alone it sits at the
        // end of the line instead of making it two rows tall.
        let has_buttons = !line.choices.is_empty() || pull.is_some();
        let (inline, trailing) = if has_buttons {
            (later, None)
        } else {
            (None, later)
        };
        let buttons = self.render_need_choices(
            &slot,
            bug,
            &line.text,
            &line.choices,
            line.suggested,
            pull.into_iter().chain(inline).collect(),
            theme,
            cx,
        );
        let from = line
            .thread
            .as_deref()
            .map(|thread| threads::conversation_title(self.state.read(cx), thread));
        let hover = theme.glass_hover();
        let open = match (&line.thread, &line.crew) {
            (Some(thread), _) => Some((thread.clone(), false)),
            (None, Some(crew)) => Some((crew.clone(), true)),
            (None, None) => None,
        };
        let place = frame.place;
        let bug = bug.to_owned();
        frame
            .row(
                place.row_id(&slot),
                line.text.clone(),
                // A tap sends the whole line as the person's words, so one
                // that offers answers is shown whole (`clean_needs` keeps it
                // to 200 characters).
                !line.choices.is_empty(),
                from.as_deref(),
                None,
                buttons,
                trailing,
                theme,
            )
            .when(open.is_some() || place == Place::Page, |el| {
                el.cursor_pointer()
                    .hover(move |el| el.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| match &open {
                        Some((thread, false)) => this.open_chat(thread.clone(), cx),
                        Some((crew, true)) if place == Place::Page => {
                            this.open_chat_for_attention(crew.clone(), cx)
                        }
                        Some((crew, true)) => this.open_child_chat_tab(crew, cx),
                        None => this.open_bug_overview(bug.clone(), cx),
                    }))
            })
            .into_any_element()
    }

    /// A bug's session with its Overview beside it.
    pub(super) fn open_bug_overview(&mut self, bug: String, cx: &mut Context<Self>) {
        self.open_chat(bug, cx);
        self.open_hive_overview_after_switch(false, cx);
    }

    /// The quiet end of a list: "2 put off", and under it each of them with
    /// "Bring back". `None` when nothing is put off.
    pub(super) fn render_put_off(
        &self,
        fold: Fold,
        put_off: &[PutOff],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if put_off.is_empty() {
            return None;
        }
        let open = self.hive.needs.unfolded.contains(&fold);
        let label = put_off_label(put_off);
        let now = chrono::Local::now();
        let toggle = popover::keyboard_button(div(), theme)
            .id("hive-put-off")
            .debug_selector(|| "hive-put-off".into())
            .aria_label(SharedString::from(label.clone()))
            .aria_expanded(open)
            .self_start()
            .px(px(8.0))
            .py(px(4.0))
            .gap(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|el| el.bg(theme.glass_hover()))
            .text_size(crate::typography::ui_rems(12.0))
            .text_color(theme.text_faint)
            .on_click(cx.listener(move |this, _, _, cx| {
                let unfolded = &mut this.hive.needs.unfolded;
                if !unfolded.remove(&fold) {
                    unfolded.insert(fold.clone());
                }
                cx.notify();
            }))
            .child(SharedString::from(label))
            .child(
                icon(if open {
                    icons::ALT_ARROW_DOWN
                } else {
                    icons::ALT_ARROW_RIGHT
                })
                .size(px(10.0))
                .text_color(theme.text_faint),
            );
        let rows = open.then(|| {
            put_off.iter().enumerate().map(|(ix, line)| {
                let when: SharedString = line
                    .until_ms
                    .and_then(local_ms)
                    .map_or_else(|| "Let go".to_owned(), |at| wake_label(at, now))
                    .into();
                let (bug, item) = (line.bug.clone(), line.item.clone());
                div()
                    .id(("hive-put-off-row", ix))
                    .debug_selector(move || format!("hive-put-off-{ix}"))
                    .flex_none()
                    .px(px(8.0))
                    .py(px(4.0))
                    .gap(px(10.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::ui_rems(13.0))
                            .text_color(theme.text_muted)
                            .child(line.text.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_faint)
                            .child(when),
                    )
                    .child(
                        widgets::action_button(theme, widgets::ActionTone::Quiet)
                            .id(("hive-bring-back", ix))
                            .debug_selector(move || format!("hive-bring-back-{ix}"))
                            .aria_label(SharedString::from(format!("Bring back: {}", line.text)))
                            .flex_none()
                            .min_h(px(26.0))
                            .py(px(3.0))
                            .px(px(8.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.bring_need_back(&bug, &item, cx);
                            }))
                            .child("Bring back"),
                    )
                    .into_any_element()
            })
        });
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .child(toggle)
                .children(rows.into_iter().flatten().collect::<Vec<_>>())
                .into_any_element(),
        )
    }

    /// The Later menu, while it is up.
    pub(super) fn render_later_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.hive.needs.later.clone()?;
        let theme = Theme::of(cx).for_popup();
        let now = chrono::Local::now();
        let mut card = popover::popover_card(&theme)
            .id("hive-later-card")
            .w(px(220.0))
            .flex()
            .flex_col()
            .role(gpui::Role::Menu)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.hive.needs.close_menu();
                cx.notify();
            }));
        let presets = snooze_presets(now);
        let rows = presets
            .into_iter()
            .map(|preset| {
                (
                    preset.label,
                    Some(wake_label(preset.until, now)),
                    Some(preset.until.timestamp_millis()),
                )
            })
            .chain([(LET_GO, None, None)]);
        for (ix, (label, when, until_ms)) in rows.enumerate() {
            if until_ms.is_none() {
                card = card.child(popover::menu_separator());
            }
            let menu = menu.clone();
            card = card.child(
                popover::menu_row(&theme, false, format!("hive-later-{ix}"))
                    .id(("hive-later", ix))
                    .debug_selector(move || {
                        if until_ms.is_some() {
                            format!("hive-later-{ix}")
                        } else {
                            "hive-later-let-go".into()
                        }
                    })
                    .tab_index(0)
                    .role(gpui::Role::MenuItem)
                    .aria_label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.hive.needs.close_menu();
                        this.put_need_off(&menu.bug, &menu.item, until_ms, cx);
                    }))
                    .child(div().flex_1().child(label))
                    .children(when.map(|when| {
                        div()
                            .flex_none()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_faint)
                            .child(SharedString::from(when))
                    })),
            );
        }
        Some(popover::menu_at(
            "hive-later",
            menu.position,
            card.into_any_element(),
            None,
        ))
    }

    /// Put `item` off until `until_ms`, or let it go, then offer to undo it.
    pub(super) fn put_need_off(
        &mut self,
        bug: &str,
        item: &str,
        until_ms: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let mut op = serde_json::json!({ "op": "snoozeHiveNeed", "chatId": bug, "item": item });
        if let Some(until_ms) = until_ms {
            op["untilMs"] = until_ms.into();
        }
        let undo = sidebar_undo::UndoAction::NeedPutOff {
            bug: bug.to_owned(),
            item: item.to_owned(),
            until_ms,
        };
        self.send_need_op(op, Some(undo), cx);
    }

    pub(super) fn bring_need_back(&mut self, bug: &str, item: &str, cx: &mut Context<Self>) {
        self.send_need_op(sidebar_undo::bring_back_op(bug, item), None, cx);
    }

    /// In a task of its own, so the next sidebar change can't drop the
    /// answer its undo waits for.
    fn send_need_op(
        &mut self,
        op: serde_json::Value,
        undo: Option<sidebar_undo::UndoAction>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(test)]
        self.hive.needs.requests.push(op.clone());
        cx.notify();
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            return;
        };
        let action = crate::user_error::sidebar_action(&op);
        cx.spawn(async move |this, cx| {
            let reply = engine.client().call(methods::MUTATE, op).await;
            this.update(cx, |shell, cx| {
                match (reply, undo) {
                    (Ok(_), Some(undo)) => shell.offer_undo(undo, cx),
                    (Ok(_), None) => {}
                    (Err(err), _) => {
                        let message = crate::user_error::rpc(action, &err);
                        shell.show_notice(crate::toast::ToastKind::Error, message, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// One timer for the soonest line that comes back, over every bug: the
    /// lists, the counts and the app icon then take it in with no other
    /// update. Runs on every state change; nothing is set while no line
    /// waits.
    pub(in crate::shell) fn schedule_need_wake(&mut self, cx: &mut Context<Self>) {
        let now_ms = Utc::now().timestamp_millis();
        let next = self
            .state
            .read(cx)
            .sidebar_preferences
            .hive_needs
            .iter()
            .filter_map(|needs| needs.next_return(now_ms))
            .min();
        if next == self.hive.needs.wake.as_ref().map(|(at, _)| *at) {
            return;
        }
        self.hive.needs.wake = next.map(|at| {
            let wait = std::time::Duration::from_millis((at - now_ms).max(0) as u64 + 50);
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| {
                    this.hive.needs.wake = None;
                    this.sync_dock_badge(cx);
                    cx.notify();
                })
                .ok();
            });
            (at, task)
        });
    }

    /// Fixture hook: `fold`'s put-off lines unfolded (`None`: the page's).
    pub fn fixture_unfold_put_off(&mut self, bug: Option<String>, cx: &mut Context<Self>) {
        self.hive
            .needs
            .unfolded
            .insert(bug.map_or(Fold::Page, Fold::Bug));
        cx.notify();
    }

    /// Fixture hook: the Later menu of `bug`'s line `item`, at `position`.
    pub fn fixture_open_later(
        &mut self,
        bug: String,
        item: String,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.hive.needs.later = Some(LaterMenu {
            bug,
            item,
            position,
        });
        cx.notify();
    }
}
