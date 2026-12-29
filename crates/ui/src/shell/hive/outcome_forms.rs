//! The two answers an outcome needs from the person (docs/design/hive.md
//! §10), each in a panel over the window.
//!
//! **How it's measured.** The whole command its host will run, where, how
//! often and for how long. The person may change the command and how often.
//! "Track it" sends exactly what the panel shows, and it is the only control
//! in the app that approves a measurement: a list only opens this panel. The
//! command sits in a plain text field, which draws every character as it is
//! (no chips, no Markdown), starts at its first line, and says so when it is
//! taller than the field.
//!
//! **The goal.** A target and a weekly budget in turns.

use super::outcome::small;
use super::*;
use crate::composer::{ComposerInput, ComposerInputEvent, TEXT_EDITOR_CONTEXT};
use crate::settings::widgets;
use halterio_proto::hive::{
    ApproveOutcome, Better, HiveOutcome, MAX_WEEKLY_TURNS, MeasureEvery, OutcomeAction,
    check_command, check_target, clean_weekly_turns,
};

/// The command's field, at most: about twelve lines.
const COMMAND_HEIGHT: f32 = 228.0;

pub(in crate::shell) enum Panel {
    Review(Review),
    Goal(Goal),
}

impl Panel {
    /// The bug and the outcome it is about.
    fn about(&self) -> (&str, &str) {
        match self {
            Self::Review(form) => (&form.bug, &form.id),
            Self::Goal(form) => (&form.bug, &form.id),
        }
    }
}

pub(in crate::shell) struct Review {
    bug: String,
    id: String,
    title: String,
    why: Option<String>,
    command: Entity<ComposerInput>,
    every: MeasureEvery,
    timeout_secs: u32,
    error: Option<SharedString>,
    _edited: Subscription,
}

pub(in crate::shell) struct Goal {
    bug: String,
    id: String,
    title: String,
    /// "8 now, 14 at the start".
    now: Option<String>,
    better: Better,
    unit: Option<String>,
    target: Entity<ComposerInput>,
    turns: Entity<ComposerInput>,
    error: Option<SharedString>,
    _edited: [Subscription; 2],
}

/// A target as typed: a plain number.
pub(super) fn parse_target(text: &str) -> Result<f64, String> {
    let text = text.trim().trim_end_matches('%').trim_end();
    if text.is_empty() {
        return Err("Say which number it should get to.".into());
    }
    if text.contains(',') {
        return Err("Write it without commas, with a point for decimals: 4.5.".into());
    }
    text.parse::<f64>()
        .map_err(|_| "The target must be a number.".to_owned())
        .and_then(check_target)
}

/// A weekly budget as typed.
pub(super) fn parse_turns(text: &str) -> Result<u32, String> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|turns| (1..=MAX_WEEKLY_TURNS).contains(turns))
        .ok_or_else(|| format!("The budget is 1 to {MAX_WEEKLY_TURNS} turns a week."))
}

/// "It starts working on this by itself, …".
pub(super) fn goal_line(turns: u32) -> String {
    let turns = if turns == 1 {
        "1 turn".to_owned()
    } else {
        format!("{turns} turns")
    };
    format!(
        "It starts working on this by itself, at most {turns} a week. Your own messages don’t count."
    )
}

/// `path` with the person's home as "~", on any system: another computer's
/// home isn't known here.
pub(super) fn tilde(path: &str) -> String {
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    let rest = match parts.as_slice() {
        ["", "Users" | "home", _, rest @ ..] => rest,
        [drive, "Users", _, rest @ ..] if drive.len() == 2 && drive.ends_with(':') => rest,
        _ => return path.to_owned(),
    };
    let separator = if path.contains('\\') { "\\" } else { "/" };
    std::iter::once("~")
        .chain(rest.iter().copied())
        .collect::<Vec<_>>()
        .join(separator)
}

/// "2 minutes", "90 seconds".
fn limit_words(secs: u32) -> String {
    match secs {
        60 => "1 minute".into(),
        secs if secs % 60 == 0 => format!("{} minutes", secs / 60),
        1 => "1 second".into(),
        secs => format!("{secs} seconds"),
    }
}

/// What to say when the command is taller than its field.
pub(super) fn more_line(command: &str) -> String {
    match command.lines().count() {
        0 | 1 => "This is only part of the command. Scroll to read all of it.".into(),
        lines => format!("This is only part of the command. Scroll to read all {lines} lines."),
    }
}

impl Shell {
    /// Where the host will run it: the bug's project's folder, or its own
    /// when it has no project (`HiveOutcomes::project_folder`). Not where its
    /// session works, which may be a worktree. `None` when this view doesn't
    /// know.
    fn outcome_folder(&self, bug: &str, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        let chat = state.chats.iter().find(|chat| chat.id == bug)?;
        match chat.space_id.as_deref() {
            Some(space) => state.space_row(space).map(|space| space.path.clone()),
            None => chat.cwd.clone(),
        }
        .filter(|path| !path.is_empty())
    }

    /// "Runs on Studio, in ~/code/kestrel, as you".
    pub(super) fn runs_where(&self, bug: &str, cx: &App) -> String {
        let state = self.state.read(cx);
        let device = state
            .chats
            .iter()
            .find(|chat| chat.id == bug)
            .map_or("", |chat| chat.device_id.as_str());
        let place = host_line::place(state, device);
        match self.outcome_folder(bug, cx) {
            Some(folder) => format!("Runs on {place}, in {}, as you", tilde(&folder)),
            None => format!("Runs on {place}, as you"),
        }
    }

    /// Show the measurement a bug proposed, whole, for the person to approve.
    pub(super) fn open_outcome_review(
        &mut self,
        bug: &str,
        outcome: &HiveOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let command = cx.new(|cx| {
            ComposerInput::with_context(
                "The command that prints the number",
                TEXT_EDITOR_CONTEXT,
                cx,
            )
            .with_viewport_height(COMMAND_HEIGHT)
            .with_text_metrics(12.5, 19.0)
            .with_monospace()
            .with_tab_stop()
        });
        command.update(cx, |input, cx| {
            input.set_text(outcome.command.clone(), cx);
            // A command is read from its first line.
            input.caret_to_start(cx);
        });
        let edited = cx.subscribe(&command, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited)
                && let Some(Panel::Review(form)) = &mut this.hive.outcomes.panel
            {
                form.error = None;
            }
            cx.notify();
        });
        window.focus(&command.focus_handle(cx), cx);
        self.hive.outcomes.panel = Some(Panel::Review(Review {
            bug: bug.to_owned(),
            id: outcome.id.clone(),
            title: outcome.title.clone(),
            why: outcome.why.clone(),
            command,
            every: outcome.every,
            timeout_secs: outcome.timeout_secs,
            error: None,
            _edited: edited,
        }));
        cx.notify();
    }

    /// Set or change where the number should get to, from what the bug
    /// suggested or what is set now.
    pub(super) fn open_outcome_goal(
        &mut self,
        bug: &str,
        outcome: &HiveOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = |label: &'static str, text: String, cx: &mut Context<Self>| {
            let input = cx.new(|cx| {
                ComposerInput::with_context(label, TEXT_EDITOR_CONTEXT, cx)
                    .with_single_line()
                    .with_text_metrics(13.0, 20.0)
                    .with_tab_stop()
            });
            input.update(cx, |input, cx| input.set_text(text, cx));
            let edited = cx.subscribe(&input, |this: &mut Shell, _, event, cx| {
                if matches!(event, ComposerInputEvent::Edited)
                    && let Some(Panel::Goal(form)) = &mut this.hive.outcomes.panel
                {
                    form.error = None;
                }
                cx.notify();
            });
            (input, edited)
        };
        let target = outcome
            .target
            .or(outcome.suggested_target)
            .map(|target| target.to_string())
            .unwrap_or_default();
        let turns =
            clean_weekly_turns(outcome.weekly_turns.or(outcome.suggested_weekly_turns)).to_string();
        let (target, target_edited) = field("Target", target, cx);
        let (turns, turns_edited) = field("Turns a week", turns, cx);
        window.focus(&target.focus_handle(cx), cx);
        let now = outcome.latest().map(|now| match outcome.baseline {
            Some(start) if outcome.points.len() > 1 => format!(
                "{} now, {} at the start",
                outcome.value(now),
                outcome.value(start)
            ),
            _ => format!("{} now", outcome.value(now)),
        });
        self.hive.outcomes.panel = Some(Panel::Goal(Goal {
            bug: bug.to_owned(),
            id: outcome.id.clone(),
            title: outcome.title.clone(),
            now,
            better: outcome.better,
            unit: outcome.unit.clone(),
            target,
            turns,
            error: None,
            _edited: [target_edited, turns_edited],
        }));
        cx.notify();
    }

    pub(super) fn close_outcome_panel(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.hive.outcomes.panel.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    /// The outcome the open panel is about, when it is still the bug's: a
    /// bug may propose another one meanwhile.
    fn panel_outcome(&self, cx: &App) -> Option<HiveOutcome> {
        let (bug, id) = self.hive.outcomes.panel.as_ref()?.about();
        self.bug_outcome(bug, cx).filter(|outcome| outcome.id == id)
    }

    /// Approve the measurement as the panel shows it, word for word.
    pub(super) fn track_it(&mut self, cx: &mut Context<Self>) {
        if self.panel_outcome(cx).is_none() {
            return;
        }
        let Some(Panel::Review(form)) = &self.hive.outcomes.panel else {
            return;
        };
        let command = form.command.read(cx).text().to_owned();
        if check_command(&command).is_err() {
            return;
        }
        let bug = form.bug.clone();
        let approve = ApproveOutcome {
            chat_id: bug.clone(),
            id: form.id.clone(),
            command,
            every: form.every,
            timeout_secs: Some(form.timeout_secs),
            folder: self.outcome_folder(&bug, cx),
        };
        let about = (bug.clone(), form.id.clone());
        let mut params = serde_json::json!(approve);
        // Its host, when that isn't this computer.
        if let Some(device) = self.hive_files_params(&bug, None, cx).get("targetDeviceId") {
            params["targetDeviceId"] = device.clone();
        }
        self.call_outcome(
            methods::APPROVE_HIVE_OUTCOME,
            &bug,
            params,
            cx,
            move |shell, error, cx| shell.panel_answered("track it", (&about.0, &about.1), error, cx),
        );
    }

    fn set_goal(&mut self, cx: &mut Context<Self>) {
        if self.panel_outcome(cx).is_none() {
            return;
        }
        let Some(Panel::Goal(form)) = &self.hive.outcomes.panel else {
            return;
        };
        let (Ok(target), Ok(weekly_turns)) = (
            parse_target(form.target.read(cx).text()),
            parse_turns(form.turns.read(cx).text()),
        ) else {
            return;
        };
        let (bug, id) = (form.bug.clone(), form.id.clone());
        let about = (bug.clone(), id.clone());
        let mut params = self.hive_files_params(&bug, None, cx);
        params["action"] = serde_json::json!(OutcomeAction::SetGoal {
            id,
            target,
            weekly_turns,
        });
        self.call_outcome(methods::HIVE_OUTCOME, &bug, params, cx, move |shell, error, cx| {
            shell.panel_answered("set the goal", (&about.0, &about.1), error, cx)
        });
    }

    /// The host answered about `about` (the bug and its outcome): its panel
    /// closes, or stays with what went wrong. Another one opened meanwhile is
    /// left as it is.
    fn panel_answered(
        &mut self,
        verb: &'static str,
        about: (&str, &str),
        error: Option<halterio_rpc::RpcError>,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .hive
            .outcomes
            .panel
            .as_ref()
            .is_some_and(|panel| panel.about() == about);
        let Some(error) = error else {
            if open {
                self.close_outcome_panel(cx);
            }
            return;
        };
        let message = crate::user_error::rpc(verb, &error);
        match self.hive.outcomes.panel.as_mut().filter(|_| open) {
            Some(Panel::Review(form)) => form.error = Some(message.into()),
            Some(Panel::Goal(form)) => form.error = Some(message.into()),
            // Closed meanwhile.
            None => self.show_notice(crate::toast::ToastKind::Error, message, cx),
        }
    }

    pub(super) fn render_outcome_panel(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).clone();
        let current = self.panel_outcome(cx).is_some();
        let (bug, _) = self.hive.outcomes.panel.as_ref()?.about();
        let busy = self.hive.outcomes.busy.contains(bug);
        let bug_name = self.bug_title(bug, cx);
        let (body, error, ready, action) = match self.hive.outcomes.panel.as_ref()? {
            Panel::Review(form) => {
                let check = check_command(form.command.read(cx).text()).err();
                (
                    self.render_review(form, &bug_name, &theme, cx),
                    check.map(Into::into).or(form.error.clone()),
                    check_command(form.command.read(cx).text()).is_ok(),
                    ("Track it", "hive-outcome-track-it"),
                )
            }
            Panel::Goal(form) => {
                let target = parse_target(form.target.read(cx).text());
                let turns = parse_turns(form.turns.read(cx).text());
                let ready = target.is_ok() && turns.is_ok();
                let check = target.err().or(turns.err());
                (
                    self.render_goal(form, &theme, cx),
                    check.map(Into::into).or(form.error.clone()),
                    ready,
                    ("Set goal", "hive-outcome-goal-save"),
                )
            }
        };
        let error: Option<SharedString> = if current {
            error
        } else {
            Some(
                format!("{bug_name} changed what it proposes. Close this and look at the new one.")
                    .into(),
            )
        };
        let ready = ready && current && !busy;
        let is_review = matches!(self.hive.outcomes.panel, Some(Panel::Review(_)));
        let (label, selector) = action;
        let confirm = small(
            widgets::ActionTone::Solid,
            match (busy, is_review) {
                (true, true) => "Starting…",
                (true, false) => "Saving…",
                _ => label,
            },
            &theme,
        )
        .id(selector)
        .debug_selector(move || selector.into())
        .min_h(px(32.0))
        .px(px(14.0))
        .when(!ready, |el| el.opacity(0.5).cursor_default())
        .when(ready, |el| {
            el.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if is_review {
                    this.track_it(cx);
                } else {
                    this.set_goal(cx);
                }
            }))
        });
        let width = (f32::from(viewport.width) - 48.0).min(if is_review { 600.0 } else { 420.0 });
        let card = popover::dialog_card(&theme)
            .id("hive-outcome-panel")
            .debug_selector(|| "hive-outcome-panel".into())
            .role(gpui::Role::Dialog)
            .w(px(width))
            .max_h(px((f32::from(viewport.height) - 48.0).max(240.0)))
            .overflow_y_scroll()
            .gap(px(14.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                match file_edit::editor_key(&event.keystroke) {
                    Some(file_edit::EditorKey::Cancel) => {
                        this.close_outcome_panel(cx);
                    }
                    // Only a press on "Track it" approves a command.
                    Some(file_edit::EditorKey::Save) => this.set_goal(cx),
                    None => return,
                }
                cx.stop_propagation();
            }))
            .children(body)
            .children(error.map(|error| {
                div()
                    .debug_selector(|| "hive-outcome-panel-error".into())
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.danger)
                    .child(error)
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        small(widgets::ActionTone::Quiet, "Cancel", &theme)
                            .id("hive-outcome-panel-cancel")
                            .debug_selector(|| "hive-outcome-panel-cancel".into())
                            .min_h(px(32.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_outcome_panel(cx);
                            })),
                    )
                    .child(confirm),
            );
        Some(popover::modal(
            "hive-outcome-modal",
            viewport,
            card.into_any_element(),
        ))
    }

    fn render_review(
        &self,
        form: &Review,
        bug_name: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let input = form.command.read(cx);
        let clipped = input.measured_content_height() > COMMAND_HEIGHT;
        let more = clipped.then(|| more_line(input.text()));
        let mut why = format!("{bug_name} wants to run this and keep the number it prints last.");
        if let Some(words) = &form.why {
            why = format!("{why} In its words: “{words}”");
        }
        let often = [MeasureEvery::Hour, MeasureEvery::Day, MeasureEvery::Week]
            .into_iter()
            .enumerate()
            .map(|(ix, every)| {
                let picked = form.every == every;
                let words = every.words();
                let mut label = words.to_owned();
                label[..1].make_ascii_uppercase();
                small(
                    if picked {
                        widgets::ActionTone::Filled
                    } else {
                        widgets::ActionTone::Quiet
                    },
                    label,
                    theme,
                )
                .id(("hive-outcome-every", ix))
                .debug_selector(move || format!("hive-outcome-every-{ix}"))
                .role(gpui::Role::RadioButton)
                .aria_toggled(if picked {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Panel::Review(form)) = &mut this.hive.outcomes.panel {
                        form.every = every;
                        cx.notify();
                    }
                }))
            });
        vec![
            popover::dialog_title(theme, &format!("Track “{}”?", form.title)).into_any_element(),
            popover::dialog_body(theme, why).into_any_element(),
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    popover::dialog_field(form.command.clone().into_any_element())
                        .debug_selector(|| "hive-outcome-command".into()),
                )
                .children(more.map(|more| {
                    div()
                        .debug_selector(|| "hive-outcome-command-more".into())
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.warning)
                        .child(SharedString::from(more))
                }))
                .into_any_element(),
            div()
                .flex_none()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .id("hive-outcome-every")
                .role(gpui::Role::RadioGroup)
                .aria_label("How often")
                .children(often)
                .into_any_element(),
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child(
                    div()
                        .debug_selector(|| "hive-outcome-where".into())
                        .child(SharedString::from(self.runs_where(&form.bug, cx))),
                )
                .child(SharedString::from(format!(
                    "Stopped if it takes more than {}. It can do anything you can do there.",
                    limit_words(form.timeout_secs)
                )))
                .into_any_element(),
        ]
    }

    fn render_goal(&self, form: &Goal, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let side = match form.better {
            Better::Lower => "or less",
            Better::Higher => "or more",
        };
        let after = match &form.unit {
            Some(unit) => format!("{unit} {side}"),
            None => side.to_owned(),
        };
        let field = |selector: &'static str,
                     label: &'static str,
                     input: &Entity<ComposerInput>,
                     after: String| {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child(label)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            popover::dialog_field(input.clone().into_any_element())
                                .w(px(120.0))
                                .debug_selector(move || selector.into()),
                        )
                        .child(SharedString::from(after)),
                )
                .into_any_element()
        };
        let turns = parse_turns(form.turns.read(cx).text()).ok();
        let line = turns.map(goal_line);
        let mut parts = vec![
            popover::dialog_title(theme, &form.title).into_any_element(),
        ];
        parts.extend(
            form.now
                .clone()
                .map(|now| popover::dialog_body(theme, now).into_any_element()),
        );
        parts.push(field(
            "hive-outcome-goal-target",
            "Where it should get to",
            &form.target,
            after,
        ));
        parts.push(field(
            "hive-outcome-goal-turns",
            "Weekly budget",
            &form.turns,
            "turns".into(),
        ));
        parts.extend(line.map(|line| popover::dialog_body(theme, line).into_any_element()));
        parts
    }

    /// A bug's name as its row shows it.
    pub(super) fn bug_title(&self, bug: &str, cx: &App) -> String {
        self.state
            .read(cx)
            .chats
            .iter()
            .find(|chat| chat.id == bug)
            .map_or_else(|| "The bug".into(), bug_name)
    }

    /// Fixture hook: the panel `bug`'s outcome is waiting on: its
    /// measurement while it is proposed, else its goal.
    pub fn fixture_open_outcome_panel(
        &mut self,
        bug: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(outcome) = self.bug_outcome(bug, cx) else {
            return;
        };
        if outcome.status == halterio_proto::hive::OutcomeStatus::Proposed {
            self.open_outcome_review(bug, &outcome, window, cx);
        } else {
            self.open_outcome_goal(bug, &outcome, window, cx);
        }
    }
}

#[cfg(test)]
impl Panel {
    pub(super) fn command(&self) -> Option<&Entity<ComposerInput>> {
        match self {
            Self::Review(form) => Some(&form.command),
            Self::Goal(_) => None,
        }
    }

    pub(super) fn fields(&self) -> Option<(&Entity<ComposerInput>, &Entity<ComposerInput>)> {
        match self {
            Self::Review(_) => None,
            Self::Goal(form) => Some((&form.target, &form.turns)),
        }
    }
}
