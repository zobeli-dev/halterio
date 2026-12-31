//! The Hive page (H21, docs/design/hive.md §4): every bug on one page, from a
//! click on the word "Hive" in the sidebar. First what needs the person over
//! all of them, answered in place with the Overview's own block
//! (`needs_list.rs`), then a card a bug. Nothing here isn't in a bug's
//! Overview too; the page saves opening each one.
//!
//! It shows every bug, whatever project the sidebar is filtered to.

use super::needs_list::{BugNeeds, Fold, NeedFrame, Place, PutOff, bug_needs};
use super::*;
use crate::settings::{HiveSort, widgets};
use halterio_proto::hive::HiveOutcome;

/// Crew lines on a card.
const CARD_CREW: usize = 3;
/// The page's widest content, and the narrowest it lays two and three cards
/// beside each other at.
const MAX_WIDTH: f32 = 1080.0;
const TWO_COLUMNS: f32 = 600.0;
const THREE_COLUMNS: f32 = 940.0;

const SORTS: [(HiveSort, &str); 2] = [
    (HiveSort::NeedsYouFirst, "Needs you first"),
    (HiveSort::Sidebar, "Sidebar order"),
];

#[derive(Default)]
pub(super) struct HivePage {
    scroll: widgets::PageScroll,
    sort: widgets::SelectState,
}

/// How many cards share a row when the page is `width` wide.
pub(super) fn columns(width: f32) -> u16 {
    if width >= THREE_COLUMNS {
        3
    } else if width >= TWO_COLUMNS {
        2
    } else {
        1
    }
}

/// The page's side margins: less of them in a narrow window.
fn margin(width: f32) -> f32 {
    if width >= TWO_COLUMNS { 40.0 } else { 16.0 }
}

/// A session that waits on the person's answer to its own question: the bug's,
/// or one of its conversations.
struct Question {
    chat_id: String,
    /// The conversation's title, when it is one.
    thread: Option<String>,
    /// The dialog it asks with, when that is all it waits on.
    dialog: Option<halterio_proto::dialogs::OpenDialog>,
}

/// One bug as the page draws it.
pub(super) struct Card {
    pub row: BugRow,
    needs: BugNeeds,
    questions: Vec<Question>,
    outcome: Option<HiveOutcome>,
}

impl Card {
    /// How many lines it has under "Needs you".
    pub(super) fn waiting(&self) -> usize {
        self.needs.len()
            + self.questions.len()
            + usize::from(
                self.outcome
                    .as_ref()
                    .is_some_and(|outcome| outcome.ask(outcome::today()).is_some()),
            )
    }
}

impl Shell {
    /// Open the page, in the app's back/forward history.
    pub(super) fn open_hive_page(&mut self, cx: &mut Context<Self>) {
        self.open_nav_page(Route::Hive, NavEntry::Hive, cx);
    }

    /// Every bug, in the page's order.
    pub(super) fn hive_cards(&self, cx: &App) -> Vec<Card> {
        let state = self.state.read(cx);
        let now = Utc::now();
        let mut cards: Vec<Card> = self
            .hive_rows_in(None, cx)
            .into_iter()
            .map(|row| {
                let crew = threads::crew_union(state, &row.chat_id, now);
                let asks = |chat: &halterio_proto::Chat| {
                    state.display_status_for(chat, now) == ChatIndicator::AwaitingInput
                };
                let ask = |chat: &halterio_proto::Chat, thread: Option<String>| Question {
                    chat_id: chat.id.clone(),
                    thread,
                    dialog: state
                        .session_for(&chat.id)
                        .filter(|session| {
                            session.status != halterio_proto::SessionStatus::AwaitingInput
                        })
                        .and_then(|session| session.open_dialogs.first().cloned()),
                };
                let own = state
                    .chats
                    .iter()
                    .filter(|chat| chat.id == row.chat_id && asks(chat))
                    .map(|chat| ask(chat, None));
                let threads = threads::bug_threads(state, &row.chat_id)
                    .into_iter()
                    .filter(|chat| asks(chat))
                    .map(|chat| ask(chat, Some(threads::conversation_title(state, &chat.id))));
                Card {
                    questions: own.chain(threads).collect(),
                    needs: bug_needs(state, &row.chat_id, &crew, now),
                    outcome: self.bug_outcome(&row.chat_id, cx),
                    row,
                }
            })
            .collect();
        if self.settings.hive_sort == HiveSort::NeedsYouFirst {
            // Stable: the sidebar's order within each.
            cards.sort_by_key(|card| card.waiting() == 0);
        }
        cards
    }

    fn set_hive_sort(&mut self, sort: HiveSort, cx: &mut Context<Self>) {
        if self.settings.hive_sort != sort {
            self.settings.hive_sort = sort;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    pub(in crate::shell) fn render_hive_page(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cards = self.hive_cards(cx);
        for card in &cards {
            self.prune_answered(&card.row.chat_id, cx);
        }
        let pane = (self.viewport_width - self.sidebar_now()).max(0.0);
        let margin = margin(pane);
        let width = (pane - 2.0 * margin).min(MAX_WIDTH);
        let new_bug = widgets::text_action(theme, widgets::ActionTone::Solid, "New bug")
            .id("hive-page-new")
            .debug_selector(|| "hive-page-new".into())
            .flex_none()
            .aria_label("New bug")
            .on_click(cx.listener(|this, _, _, cx| this.open_new_bug(cx)));
        let sort = (cards.len() > 1).then(|| {
            let picked = SORTS
                .iter()
                .position(|(sort, _)| *sort == self.settings.hive_sort)
                .unwrap_or_default();
            widgets::select("hive-page-sort", "Order", theme, |shell: &mut Shell| {
                &mut shell.hive.page.sort
            })
            .options(
                SORTS.map(|(_, label)| widgets::SelectOption::new(label)),
                picked,
            )
            .on_select(|shell, ix, _, cx| shell.set_hive_sort(SORTS[ix].0, cx))
            .render(&self.hive.page.sort, cx)
            .debug_selector(|| "hive-page-sort".into())
        });
        let header = div()
            .flex_none()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(widgets::page_header(theme, "Hive", None).px(px(0.0)).flex_1())
            .children(sort)
            .child(new_bug);
        let mut column = div()
            .w_full()
            .max_w(px(MAX_WIDTH + 2.0 * margin))
            .mx_auto()
            .px(px(margin))
            .pt(px(Theme::TITLEBAR_HEIGHT + 16.0))
            .pb(px(48.0))
            .flex()
            .flex_col()
            .child(header);
        if cards.is_empty() {
            column = column.child(render_empty(theme));
        } else {
            column = column
                .children(self.render_page_needs(&cards, theme, cx))
                .child(heading("Bugs", cards.len(), theme))
                .child(
                    div()
                        .flex_none()
                        .grid()
                        .grid_cols(columns(width))
                        .gap(px(12.0))
                        .children(
                            cards
                                .iter()
                                .map(|card| self.render_card(card, theme, cx))
                                .collect::<Vec<_>>(),
                        ),
                );
        }
        let rail = widgets::rail(
            &mut self.hive.page.scroll,
            "hive-page-rail",
            theme,
            cx,
            |shell: &mut Shell| &mut shell.hive.page.scroll,
        );
        div()
            .id("hive-page-frame")
            .relative()
            .size_full()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.hive.page.scroll.set_list_hovered(*hovered) {
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("hive-page")
                    .debug_selector(|| "hive-page".into())
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.hive.page.scroll.scroll)
                    .child(column),
            )
            .children(rail)
            .into_any_element()
    }

    /// "Needs you" over every bug, in the cards' order.
    fn render_page_needs(
        &self,
        cards: &[Card],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let now = Utc::now();
        let count: usize = cards.iter().map(Card::waiting).sum();
        let mut parts = vec![heading("Needs you", count, theme).into_any_element()];
        if count == 0 {
            parts.push(
                div()
                    .py(px(6.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text_faint)
                    .child("Nothing needs you")
                    .into_any_element(),
            );
        }
        for card in cards {
            let bug = &card.row.chat_id;
            let frame = |age: Option<SharedString>| NeedFrame {
                place: Place::Page,
                face: card.row.face,
                name: card.row.name.clone(),
                age,
            };
            for question in &card.questions {
                parts.push(self.render_page_question(question, &frame(None), theme, cx));
            }
            if let Some(outcome) = &card.outcome {
                let at = outcome
                    .points
                    .last()
                    .map_or(outcome.proposed_at, |point| point.at);
                let frame = frame(Some(format_time_ago(at, now).into()));
                parts.extend(self.render_outcome_ask(bug, outcome, &frame, theme, cx));
            }
            let said = frame(
                card.needs
                    .updated_at
                    .map(|at| format_time_ago(at, now).into()),
            );
            for (ix, line) in card.needs.lines.iter().enumerate() {
                parts.push(self.render_need_line(ix, bug, line, &said, theme, cx));
            }
            for row in &card.needs.crew {
                let frame = frame(Some(row.time_ago.clone()));
                parts.push(self.render_page_crew(bug, row, &frame, theme, cx));
            }
        }
        let put_off: Vec<PutOff> = cards
            .iter()
            .flat_map(|card| card.needs.put_off.iter().cloned())
            .collect();
        parts.extend(self.render_put_off(Fold::Page, &put_off, theme, cx));
        parts
    }

    /// A bug, or one of its conversations, that asks a question of its own:
    /// it is answered in its session, where the question's panel is.
    fn render_page_question(
        &self,
        question: &Question,
        frame: &NeedFrame,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = question.chat_id.clone();
        let hover = theme.glass_hover();
        let dialog = question.dialog.as_ref().map(|dialog| dialog.id.clone());
        let title = question.dialog.as_ref().map_or_else(
            || "Answer its question".to_owned(),
            |dialog| dialog.title.clone(),
        );
        let open = {
            let (id, dialog) = (id.clone(), dialog.clone());
            outcome::small(widgets::ActionTone::Filled, "Answer…", theme)
                .id(SharedString::from(format!("hive-page-answer-{id}")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_question(&id, dialog.as_deref(), cx);
                }))
                .into_any_element()
        };
        frame
            .row(
                format!("hive-page-question-{id}"),
                title.into(),
                false,
                question.thread.as_deref(),
                None,
                None,
                Some(open),
                theme,
            )
            .cursor_pointer()
            .hover(move |el| el.bg(hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_question(&id, dialog.as_deref(), cx)
            }))
            .into_any_element()
    }

    /// The session that asks, with its dialog when it asks with one.
    fn open_question(&mut self, chat_id: &str, dialog: Option<&str>, cx: &mut Context<Self>) {
        match dialog {
            Some(dialog) => self.open_chat_dialog(chat_id.to_owned(), dialog.to_owned(), cx),
            None => self.open_chat(chat_id.to_owned(), cx),
        }
    }

    /// A crew session that waits or failed, which no line names.
    fn render_page_crew(
        &self,
        bug: &str,
        row: &ChildChatRow,
        frame: &NeedFrame,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.chat_id.clone();
        let hover = theme.glass_hover();
        let failed = row.status == ChatIndicator::Errored;
        let word = div()
            .flex_none()
            .mt(px(1.0))
            .text_size(crate::typography::ui_rems(12.0))
            .text_color(status_dot_color(row.status, theme).opacity(1.0))
            .child(if failed { "Failed" } else { "Needs you" })
            .into_any_element();
        let label = format!(
            "{}, {}, {}",
            row.title,
            frame.name,
            if failed { "failed" } else { "needs you" }
        );
        frame
            .row(
                format!("hive-page-need-{bug}-crew-{id}"),
                row.title.clone(),
                false,
                None,
                None,
                None,
                Some(word),
                theme,
            )
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(label))
            .tab_index(0)
            .cursor_pointer()
            .hover(move |el| el.bg(hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_chat_for_attention(id.clone(), cx);
            }))
            .into_any_element()
    }

    /// One bug: who it is and what it is doing, some of its crew, and its
    /// outcome. It opens the bug.
    fn render_card(&self, card: &Card, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let row = &card.row;
        let id = row.chat_id.clone();
        let (open_id, resume_id, selector) = (id.clone(), id.clone(), id.clone());
        let hover = theme.glass_hover();
        let paused = paused::bug_paused(self.state.read(cx), &id);
        let mut said: Vec<&str> = vec![&row.name];
        said.extend(row.line.attention.as_deref());
        said.extend(row.line.quiet.as_deref());
        let label = said.join(", ");
        let status = div()
            .min_w_0()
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
                |line| line.child(div().flex_none().text_color(theme.text_faint).child("·")),
            )
            .when_some(row.line.quiet.clone(), |line, text| {
                line.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text_muted)
                        .child(text),
                )
            });
        let head = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(FACE_GAP))
            .child(row.face.plate(FACE_PLATE, FACE_PITCH, None))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::typography::ui_rems(13.0))
                            .line_height(px(18.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(row.name.clone()),
                    )
                    .child(status),
            )
            .when(paused, |head| {
                let id = format!("hive-page-resume-{resume_id}");
                head.child(
                    outcome::small(widgets::ActionTone::Filled, "Resume", theme)
                        .id(SharedString::from(id.clone()))
                        .debug_selector(move || id)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_bug_paused(&resume_id, false, cx);
                        })),
                )
            });
        let crew: Vec<AnyElement> = row
            .crew
            .iter()
            .take(CARD_CREW)
            .map(|child| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(20.0))
                    .child(
                        div()
                            .flex_none()
                            .size(px(6.0))
                            .rounded_full()
                            .bg(status_dot_color(child.status, theme)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text.opacity(0.7))
                            .child(child.title.clone()),
                    )
                    .into_any_element()
            })
            .collect();
        let fact = |label: SharedString, value: SharedString| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .h(px(20.0))
                .text_size(crate::typography::ui_rems(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text_muted)
                        .child(label),
                )
                .child(div().flex_none().text_color(theme.text).child(value))
                .into_any_element()
        };
        let mut facts = Vec::new();
        if let Some(outcome) = &card.outcome {
            facts.push(fact(
                outcome.title.clone().into(),
                outcome::brief(outcome).into(),
            ));
            if let Some(budget) = outcome::budget_words(outcome, outcome::today()) {
                facts.push(fact("Budget this week".into(), budget.into()));
            }
        }
        popover::keyboard_button(div(), theme)
            .id(SharedString::from(format!("hive-card-{id}")))
            .debug_selector(move || format!("hive-card-{selector}"))
            .aria_label(SharedString::from(label))
            .min_w_0()
            .p(px(12.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(crate::theme::hairline(0.08))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .cursor_pointer()
            .hover(move |el| el.bg(hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_bug(open_id.clone(), cx);
            }))
            .child(head)
            .when(!crew.is_empty(), |el| {
                el.child(div().flex().flex_col().gap(px(2.0)).children(crew))
            })
            .when(!facts.is_empty(), |el| {
                el.child(div().flex().flex_col().gap(px(2.0)).children(facts))
            })
            .into_any_element()
    }

    /// The word in the sidebar section's header: it opens the page, while the
    /// rest of the header folds the section.
    pub(super) fn render_hive_word(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.route == Route::Hive;
        let hover = theme.text;
        popover::keyboard_button(div(), theme)
            .id("hive-word")
            .debug_selector(|| "hive-word".into())
            .aria_label("Open the Hive page")
            .flex_none()
            .rounded(px(4.0))
            .cursor_pointer()
            .text_size(crate::typography::ui_rems(12.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(if open { theme.text } else { theme.text_faint })
            .hover(move |el| el.text_color(hover))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.open_hive_page(cx);
            }))
            .child("Hive")
            .into_any_element()
    }

    /// Fixture hook: the page, scrolled to its top.
    pub fn fixture_open_hive_page(&mut self, cx: &mut Context<Self>) {
        self.open_hive_page(cx);
    }
}

fn heading(label: &'static str, count: usize, theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .mt(px(24.0))
        .mb(px(8.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .text_size(crate::typography::ui_rems(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .child(label)
        .when(count > 0, |el| {
            el.child(
                div()
                    .text_color(theme.text_faint)
                    .child(SharedString::from(count.to_string())),
            )
        })
}

/// No bug yet: what one is, over the header's New bug.
fn render_empty(theme: &Theme) -> AnyElement {
    div()
        .debug_selector(|| "hive-page-empty".into())
        .mt(px(72.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(14.0))
        .child(
            div().flex().flex_row().gap(px(10.0)).children(
                [Species::Ant, Species::Bee, Species::Firefly]
                    .map(|species| Face::from(species).plate(44.0, 3.8, None)),
            ),
        )
        .child(
            div()
                .text_size(crate::typography::ui_rems(15.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child("No bugs yet"),
        )
        .child(
            div()
                .max_w(px(380.0))
                .text_center()
                .text_size(crate::typography::ui_rems(13.0))
                .line_height(px(19.0))
                .text_color(theme.text_muted)
                .child(
                    "A bug looks after one thing for you. It starts sessions, keeps notes, and \
tells you what needs you.",
                ),
        )
        .into_any_element()
}
