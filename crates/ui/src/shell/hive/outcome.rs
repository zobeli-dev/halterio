//! A bug's outcome in the app (H20, docs/design/hive.md §10): the number it
//! tries to move, as a card in its Overview, and what it asks the person for,
//! first in "Needs you". The words and the rules are
//! `halterio_proto::hive::HiveOutcome`'s; the trend is `outcome_chart.rs`,
//! approving a measurement and setting a goal are `outcome_forms.rs`.
//!
//! The outcome comes with the synced preferences. A bug whose host has a
//! registry of its own publishes none there, so its Overview asks the host
//! (`HiveOutcome get`) with the listing it already reads.

use super::needs_list::{NeedFrame, Place};
use super::*;
use crate::settings::widgets;
use chrono::NaiveDate;
use halterio_proto::capabilities::HIVE_OUTCOMES_V1;
use halterio_proto::hive::{
    ADD_TURNS, HiveOutcome, OutcomeAction, OutcomeAsk, OutcomeStatus, week_of,
};

/// The Overview's line for a bug with no outcome.
const TRACK_A_NUMBER: &str = "Track a number…";
/// What it writes in the bug's composer, for the person to finish and send.
pub(super) const TRACK_PREFILL: &str = "Propose one number you could track and improve, and how to \
measure it from this project.";

/// What `HiveOutcome` and `ApproveHiveOutcome` answer.
#[derive(serde::Deserialize)]
pub(super) struct Reply {
    #[serde(default)]
    pub outcome: Option<HiveOutcome>,
}

/// Where "End outcome" is waiting for its second press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EndFrom {
    Card,
    List,
}

#[derive(Default)]
pub(in crate::shell) struct Outcomes {
    /// By bug, as its own host answered: only for bugs whose row isn't here.
    fetched: HashMap<String, HiveOutcome>,
    /// Bugs with an action on its way.
    pub(super) busy: HashSet<String>,
    /// The outcome whose end the person was asked to confirm, by its id.
    ending: Option<(String, EndFrom)>,
    pub(super) panel: Option<outcome_forms::Panel>,
    /// What was asked of the engine, in order (tests).
    #[cfg(test)]
    pub(super) requests: Vec<(&'static str, serde_json::Value)>,
}

impl Outcomes {
    pub(super) fn panel_open(&self) -> bool {
        self.panel.is_some()
    }
}

/// The day the budget's week is read on.
pub(super) fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

/// `bug_id`'s outcome in the synced preferences.
pub(super) fn synced<'a>(state: &'a AppState, bug_id: &str) -> Option<&'a HiveOutcome> {
    state
        .sidebar_preferences
        .hive_outcomes
        .iter()
        .find(|outcome| outcome.session_id == bug_id)
}

/// What it waits on the person for: what the sidebar and the app's icon
/// count. They don't know the outcome of a host with a registry of its own.
pub(super) fn synced_ask(state: &AppState, bug_id: &str) -> Option<OutcomeAsk> {
    synced(state, bug_id)?.ask(today())
}

/// The number now, as large as it is shown, and the rest of
/// `progress_line` under it: "from 14 · target 5 or less".
fn progress(outcome: &HiveOutcome) -> Option<(String, Option<String>)> {
    let now = outcome.value(outcome.latest()?);
    let rest = outcome.progress_line()?;
    let rest = rest
        .strip_prefix(&now)
        .and_then(|rest| rest.strip_prefix(" · "))
        .map(str::to_owned);
    Some((now, rest))
}

/// "31 of 60 turns", under a heading that says which week.
pub(super) fn budget_words(outcome: &HiveOutcome, today: NaiveDate) -> Option<String> {
    let line = outcome.budget_line(today)?;
    Some(line.strip_suffix(" this week").unwrap_or(&line).to_owned())
}

/// How much of the week's budget is spent, 0 to 1.
fn budget_fraction(outcome: &HiveOutcome, today: NaiveDate) -> Option<f32> {
    let budget = outcome.budget()?.max(1);
    let used = if outcome.week == Some(week_of(today)) {
        outcome.turns_used
    } else {
        0
    };
    Some((used as f32 / budget as f32).clamp(0.0, 1.0))
}

/// The outcome in a few words, on a bug's card on the Hive page:
/// "8 · target 5", or where it is before that.
pub(super) fn brief(outcome: &HiveOutcome) -> String {
    match (outcome.latest(), outcome.target) {
        (Some(now), Some(target)) => {
            format!("{} · target {}", outcome.value(now), outcome.value(target))
        }
        (Some(now), None) => outcome.value(now),
        (None, _) if outcome.status == OutcomeStatus::Proposed => "Proposed".into(),
        (None, _) => "Not measured yet".into(),
    }
}

/// "Measured every day · 3h ago".
fn measured_line(outcome: &HiveOutcome, busy: bool, now: DateTime<Utc>) -> String {
    let often = format!("Measured {}", outcome.every.words());
    if outcome.measuring || busy {
        return format!("{often} · measuring now…");
    }
    match outcome.points.last() {
        Some(point) => format!("{often} · {} ago", format_time_ago(point.at, now))
            .replace("now ago", "just now"),
        None => often,
    }
}

/// How `outcome` is drawn on one of the ask's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AskAction {
    /// Opens the panel that shows the command: never approves by itself.
    Review,
    NoThanks,
    SetGoal,
    NewTarget,
    AddTurns,
    MeasureAgain,
    End,
}

impl AskAction {
    /// What an ask offers, the one that goes on first.
    fn of(ask: OutcomeAsk) -> &'static [Self] {
        match ask {
            OutcomeAsk::ApproveMeasure => &[Self::Review, Self::NoThanks],
            OutcomeAsk::SetGoal => &[Self::SetGoal],
            OutcomeAsk::BudgetSpent => &[Self::AddTurns],
            OutcomeAsk::Reached => &[Self::NewTarget, Self::End],
            OutcomeAsk::MeasureFailing => &[Self::MeasureAgain, Self::End],
        }
    }

    fn label(self) -> String {
        match self {
            Self::Review => "Review…".into(),
            Self::NoThanks => "No thanks".into(),
            Self::SetGoal => "Set goal…".into(),
            Self::NewTarget => "New target…".into(),
            Self::AddTurns => format!("Add {ADD_TURNS} turns"),
            Self::MeasureAgain => "Measure again".into(),
            Self::End => "End outcome".into(),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Review => "review",
            Self::NoThanks => "no-thanks",
            Self::SetGoal => "set-goal",
            Self::NewTarget => "new-target",
            Self::AddTurns => "add-turns",
            Self::MeasureAgain => "measure-again",
            Self::End => "end",
        }
    }
}

impl Shell {
    /// `bug_id`'s outcome: the synced one, else what its host answered.
    pub(super) fn bug_outcome(&self, bug_id: &str, cx: &App) -> Option<HiveOutcome> {
        synced(self.state.read(cx), bug_id)
            .or_else(|| self.hive.outcomes.fetched.get(bug_id))
            .cloned()
    }

    /// Whether `bug_id` can have an outcome: its host and this app's engine
    /// know them.
    fn knows_outcomes(&self, bug_id: &str, cx: &App) -> bool {
        let state = self.state.read(cx);
        state.chat_host_supports(bug_id, HIVE_OUTCOMES_V1)
            && state
                .engine()
                .is_none_or(|engine| engine.engine_info().supports(HIVE_OUTCOMES_V1))
    }

    /// `HiveOutcome get` for the bug's host, when its row isn't here and it
    /// is another computer that may have one.
    pub(super) fn outcome_get_params(&self, bug_id: &str, cx: &App) -> Option<serde_json::Value> {
        if synced(self.state.read(cx), bug_id).is_some()
            || self.bug_is_here(bug_id, cx)
            || !self.knows_outcomes(bug_id, cx)
        {
            return None;
        }
        Some(self.outcome_params(bug_id, &OutcomeAction::Get, cx))
    }

    fn outcome_params(&self, bug_id: &str, action: &OutcomeAction, cx: &App) -> serde_json::Value {
        let mut params = self.hive_files_params(bug_id, None, cx);
        params["action"] = serde_json::json!(action);
        params
    }

    /// Keep what `bug_id`'s own host answered. Its row, once here, is newer
    /// than any answer.
    pub(super) fn keep_outcome(&mut self, bug_id: &str, outcome: Option<HiveOutcome>, cx: &App) {
        let fetched = &mut self.hive.outcomes.fetched;
        let own = synced(self.state.read(cx), bug_id).is_some();
        match outcome.filter(|_| !own) {
            Some(outcome) => {
                fetched.insert(bug_id.to_owned(), outcome);
            }
            None => {
                fetched.remove(bug_id);
            }
        }
    }

    /// Ask the bug's host to do `action`. `verb` finishes "Couldn’t …".
    pub(super) fn send_outcome_action(
        &mut self,
        bug_id: &str,
        action: OutcomeAction,
        verb: &'static str,
        cx: &mut Context<Self>,
    ) {
        let params = self.outcome_params(bug_id, &action, cx);
        self.call_outcome(methods::HIVE_OUTCOME, bug_id, params, cx, move |shell, error, cx| {
            if let Some(error) = error {
                let message = crate::user_error::rpc(verb, &error);
                shell.show_notice(crate::toast::ToastKind::Error, message, cx);
            }
        });
    }

    /// Call `method` on the bug's host, one at a time a bug, and take in the
    /// outcome it answers. `done` hears of a failure.
    pub(super) fn call_outcome(
        &mut self,
        method: &'static str,
        bug_id: &str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Option<halterio_rpc::RpcError>, &mut Context<Self>) + 'static,
    ) {
        if self.hive.outcomes.busy.contains(bug_id) {
            return;
        }
        #[cfg(test)]
        self.hive.outcomes.requests.push((method, params.clone()));
        cx.notify();
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            return;
        };
        self.hive.outcomes.busy.insert(bug_id.to_owned());
        let bug_id = bug_id.to_owned();
        cx.spawn(async move |this, cx| {
            let reply = engine.client().call_as::<Reply>(method, params).await;
            this.update(cx, |shell, cx| {
                shell.hive.outcomes.busy.remove(&bug_id);
                let error = match reply {
                    Ok(reply) => {
                        // This computer's own bugs publish theirs.
                        if !shell.bug_is_here(&bug_id, cx) {
                            shell.keep_outcome(&bug_id, reply.outcome, cx);
                        }
                        None
                    }
                    Err(error) => Some(error),
                };
                done(shell, error, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn measure_now(&mut self, bug_id: &str, id: String, cx: &mut Context<Self>) {
        self.send_outcome_action(bug_id, OutcomeAction::MeasureNow { id }, "measure it", cx);
    }

    fn end_outcome(&mut self, bug_id: &str, id: String, cx: &mut Context<Self>) {
        self.hive.outcomes.ending = None;
        self.send_outcome_action(bug_id, OutcomeAction::End { id }, "end the outcome", cx);
    }

    fn run_ask(
        &mut self,
        bug_id: &str,
        outcome: &HiveOutcome,
        action: AskAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = outcome.id.clone();
        match action {
            AskAction::Review => self.open_outcome_review(bug_id, outcome, window, cx),
            AskAction::SetGoal | AskAction::NewTarget => {
                self.open_outcome_goal(bug_id, outcome, window, cx)
            }
            AskAction::NoThanks => self.end_outcome(bug_id, id, cx),
            AskAction::AddTurns => self.send_outcome_action(
                bug_id,
                OutcomeAction::AddTurns {
                    id,
                    turns: ADD_TURNS,
                },
                "add the turns",
                cx,
            ),
            AskAction::MeasureAgain => self.measure_now(bug_id, id, cx),
            AskAction::End => {
                self.hive.outcomes.ending = Some((id, EndFrom::List));
                cx.notify();
            }
        }
    }

    /// "End outcome", asked again in place of the buttons.
    fn render_end_confirm(
        &self,
        slot: &str,
        bug_id: &str,
        outcome: &HiveOutcome,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (bug, id) = (bug_id.to_owned(), outcome.id.clone());
        let (end, keep) = (format!("{slot}-end-now"), format!("{slot}-keep"));
        div()
            .mt(px(6.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(crate::typography::ui_rems(12.5))
                    .text_color(theme.text_muted)
                    .child("It stops being measured, and its history goes."),
            )
            .child(
                small(widgets::ActionTone::Danger, "End outcome", theme)
                    .id(SharedString::from(end.clone()))
                    .debug_selector(move || end)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.end_outcome(&bug, id.clone(), cx);
                    })),
            )
            .child(
                small(widgets::ActionTone::Quiet, "Keep it", theme)
                    .id(SharedString::from(keep.clone()))
                    .debug_selector(move || keep)
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.hive.outcomes.ending = None;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// What the outcome asks for, as a line of "Needs you" with its buttons.
    pub(super) fn render_outcome_ask(
        &self,
        bug_id: &str,
        outcome: &HiveOutcome,
        frame: &NeedFrame,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ask = outcome.ask(today())?;
        let text = outcome.ask_line(today())?;
        let slot = match frame.place {
            Place::Overview => "hive-outcome-ask".to_owned(),
            Place::Page => format!("hive-outcome-ask-{bug_id}"),
        };
        let busy = self.hive.outcomes.busy.contains(bug_id);
        let buttons = if self.hive.outcomes.ending == Some((outcome.id.clone(), EndFrom::List)) {
            self.render_end_confirm(&slot, bug_id, outcome, theme, cx)
        } else {
            div()
                .mt(px(6.0))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .children(AskAction::of(ask).iter().enumerate().map(|(ix, action)| {
                    let id = format!("{slot}-{}", action.id());
                    let tone = if ix == 0 {
                        widgets::ActionTone::Filled
                    } else {
                        widgets::ActionTone::Quiet
                    };
                    let (bug, outcome, action) = (bug_id.to_owned(), outcome.clone(), *action);
                    small(tone, action.label(), theme)
                        .id(SharedString::from(id.clone()))
                        .debug_selector(move || id)
                        .when(busy, |el| el.opacity(0.5).cursor_default())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.run_ask(&bug, &outcome, action, window, cx);
                        }))
                }))
                .into_any_element()
        };
        let why = (ask == OutcomeAsk::MeasureFailing)
            .then(|| outcome.failure.clone())
            .flatten()
            .map(|failure| failure_line(failure, theme));
        Some(
            frame
                .row(slot, text.into(), true, None, why, Some(buttons), None, theme)
                .into_any_element(),
        )
    }

    /// The outcome's card, under who the bug is. With none, one quiet line
    /// that asks the bug to propose one. `None` where its host doesn't know
    /// outcomes.
    pub(super) fn render_overview_outcome(
        &self,
        bug_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(outcome) = self.bug_outcome(bug_id, cx) else {
            return self
                .knows_outcomes(bug_id, cx)
                .then(|| Self::render_track_a_number(theme, cx));
        };
        let day = today();
        let now = Utc::now();
        let busy = self.hive.outcomes.busy.contains(bug_id);
        let muted = |text: String| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child(SharedString::from(text))
        };
        let mut card = div()
            .id("hive-outcome")
            .debug_selector(|| "hive-outcome".into())
            .flex_none()
            .mt(px(16.0))
            .p(px(14.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(crate::theme::hairline(0.08))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(muted(outcome.title.clone()));
        match progress(&outcome) {
            Some((value, rest)) => {
                card = card.child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_baseline()
                        .gap(px(10.0))
                        .child(
                            div()
                                .debug_selector(|| "hive-outcome-value".into())
                                .text_size(crate::typography::ui_rems(26.0))
                                .line_height(crate::typography::ui_rems(32.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(SharedString::from(value)),
                        )
                        .children(rest.map(muted)),
                );
            }
            None if outcome.status == OutcomeStatus::Proposed => {
                card = card
                    .children(outcome.why.clone().map(muted))
                    .child(muted(
                        "Proposed. Nothing runs until you approve how it’s measured.".into(),
                    ));
            }
            None => card = card.child(muted("No measurement yet".into())),
        }
        card = card.children(
            outcome_chart::chart(&outcome, theme).map(|chart| div().mt(px(8.0)).child(chart)),
        );
        if let (Some(words), Some(fraction), Some(budget)) = (
            budget_words(&outcome, day),
            budget_fraction(&outcome, day),
            outcome.budget(),
        ) {
            card = card.child(render_budget(words, fraction, budget, theme));
        }
        if outcome.status != OutcomeStatus::Proposed {
            card = card.child(
                muted(measured_line(&outcome, busy, now))
                    .mt(px(8.0))
                    .debug_selector(|| "hive-outcome-measured".into()),
            );
        }
        // Three in a row are said in "Needs you", with what to do about it.
        if let Some(failure) = outcome
            .failure
            .clone()
            .filter(|_| outcome.ask(day) != Some(OutcomeAsk::MeasureFailing))
        {
            card = card.child(
                div()
                    .debug_selector(|| "hive-outcome-failure".into())
                    .child(failure_line(format!("The last one failed. {failure}"), theme)),
            );
        }
        Some(
            card.children(self.render_outcome_actions(bug_id, &outcome, busy, theme, cx))
                .into_any_element(),
        )
    }

    /// Edit goal…, Measure now and End outcome. Before the measurement is
    /// approved there is nothing to do here: "Needs you" asks for it.
    fn render_outcome_actions(
        &self,
        bug_id: &str,
        outcome: &HiveOutcome,
        busy: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if matches!(
            outcome.status,
            OutcomeStatus::Proposed | OutcomeStatus::Other
        ) {
            return None;
        }
        if self.hive.outcomes.ending == Some((outcome.id.clone(), EndFrom::Card)) {
            return Some(self.render_end_confirm("hive-outcome", bug_id, outcome, theme, cx));
        }
        let measuring = busy || outcome.measuring;
        let edit = (outcome.target.is_some()).then(|| {
            let (bug, outcome) = (bug_id.to_owned(), outcome.clone());
            small(widgets::ActionTone::Filled, "Edit goal…", theme)
                .id("hive-outcome-edit")
                .debug_selector(|| "hive-outcome-edit".into())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_outcome_goal(&bug, &outcome, window, cx);
                }))
        });
        let (bug, id) = (bug_id.to_owned(), outcome.id.clone());
        // Before there is a goal it is the first button.
        let tone = if edit.is_some() {
            widgets::ActionTone::Quiet
        } else {
            widgets::ActionTone::Filled
        };
        let measure = small(tone, "Measure now", theme)
            .id("hive-outcome-measure")
            .debug_selector(|| "hive-outcome-measure".into())
            .when(measuring, |el| el.opacity(0.5).cursor_default())
            .when(!measuring, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| {
                    this.measure_now(&bug, id.clone(), cx);
                }))
            });
        let id = outcome.id.clone();
        let end = small(widgets::ActionTone::QuietDanger, "End outcome", theme)
            .id("hive-outcome-end")
            .debug_selector(|| "hive-outcome-end".into())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.hive.outcomes.ending = Some((id.clone(), EndFrom::Card));
                cx.notify();
            }));
        Some(
            div()
                .mt(px(8.0))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .children(edit)
                .child(measure)
                .child(end)
                .into_any_element(),
        )
    }

    fn render_track_a_number(theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .mt(px(12.0))
            .flex()
            .flex_none()
            .child(
                small(widgets::ActionTone::Quiet, TRACK_A_NUMBER, theme)
                    .id("hive-outcome-track")
                    .debug_selector(|| "hive-outcome-track".into())
                    .ml(px(-10.0))
                    .on_click(cx.listener(|this, _, window, cx| {
                        // What the person has typed stays.
                        if !this.composer.read(cx).has_draft(cx) {
                            this.composer.update(cx, |composer, cx| {
                                composer.prefill(TRACK_PREFILL.to_owned(), cx)
                            });
                        }
                        let handle = this.composer.focus_handle(cx);
                        window.focus(&handle, cx);
                    })),
            )
            .into_any_element()
    }

    /// Fixture hook: `outcome` as its bug's own host answered it.
    pub fn fixture_fetched_outcome(&mut self, outcome: HiveOutcome, cx: &mut Context<Self>) {
        let bug = outcome.session_id.clone();
        self.hive.outcomes.fetched.insert(bug, outcome);
        cx.notify();
    }
}

/// A small button as "Needs you" and the card use: 26 px, its label its name.
pub(super) fn small(
    tone: widgets::ActionTone,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> SmallButton {
    let label = label.into();
    SmallButton(
        widgets::action_button(theme, tone)
            .flex_none()
            .min_h(px(26.0))
            .py(px(3.0))
            .child(label.clone()),
        label,
    )
}

/// [`small`] before its id: a label for a screen reader needs one.
pub(super) struct SmallButton(gpui::Div, SharedString);

impl SmallButton {
    pub(super) fn id(self, id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
        self.0.id(id).aria_label(self.1)
    }
}

fn failure_line(failure: String, theme: &Theme) -> AnyElement {
    div()
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(theme.danger)
        .line_clamp(4)
        .child(SharedString::from(failure))
        .into_any_element()
}

/// "Budget this week  31 of 60 turns" over its bar.
fn render_budget(words: String, fraction: f32, budget: u32, theme: &Theme) -> AnyElement {
    let color = if fraction >= 1.0 {
        theme.warning
    } else {
        theme.accent
    };
    div()
        .debug_selector(|| "hive-outcome-budget".into())
        .mt(px(12.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .text_size(crate::typography::ui_rems(12.0))
        .child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_color(theme.text_muted)
                        .child("Budget this week"),
                )
                .child(
                    div()
                        .text_color(theme.text)
                        .child(SharedString::from(words)),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(4.0))
                .rounded_full()
                .bg(crate::theme::ink(0.10))
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(fraction))
                        .rounded_full()
                        .bg(color),
                ),
        )
        .child(
            div()
                .text_color(theme.text_faint)
                .child(SharedString::from(format!(
                    "At {budget} it stops starting work and asks you. Your own messages still \
go through."
                ))),
        )
        .into_any_element()
}
