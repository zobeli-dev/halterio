//! A session's persistent goal at the composer (IM3, docs/design/goals.md):
//! `/goal <text>` and the target button set one. The button arms the draft
//! the way the bug button arms Debug (DAN-108): it tints, a "Goal" chip joins
//! the chip row, and the next send sets the words as the goal. On the
//! new-session canvas the words start the session and become its goal too.
//! While a goal exists, a strip in
//! the composer dock, like the usage-limit strip, shows the goal, the time
//! spent and the turns used, with Pause, Resume, Mark achieved and Clear.
//!
//! The goal is a registry row its host writes, so this reads the same for a
//! session on another computer, and the buttons go to that host. The copy is
//! pure, so its wording is tested without a window.

use chrono::{DateTime, Utc};
use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*, px};
use halterio_proto::goals::{GoalAction, GoalStatus, SessionGoal, span};
use halterio_rpc::methods;

use crate::composer::{Composer, QUEUE_COMPOSER_OVERLAP};
use crate::icons::{self, icon};
use crate::popover;
use crate::theme::Theme;

const SIDE_INSET: f32 = 16.0;
const ROW_HEIGHT: f32 = 44.0;

/// `/goal <text>`: the text, trimmed. `None` when the draft is something else;
/// `Some("")` for a bare `/goal`.
pub fn command_text(draft: &str) -> Option<&str> {
    let rest = draft.strip_prefix("/goal")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim())
}

pub const COMMAND_NAME: &str = "goal";
pub const COMMAND_DESCRIPTION: &str =
    "Halterio: keep working on this until it\u{2019}s done (a goal for the session)";
pub const COMMAND_HINT: &str = "what to achieve";
pub const MISSING_TEXT: &str =
    "Say what the goal is after /goal, for example: /goal make every test pass";
pub const NO_SESSION: &str =
    "To start a session with a goal, turn on Goal with the target button, then send";
pub const SIDE_CHAT: &str =
    "A side chat can\u{2019}t have a goal. Set one on the session that started it";

/// The armed goal's chip label.
pub(crate) const CHIP_LABEL: &str = "Goal";
pub(crate) const BUTTON_LABEL: &str = "Set a goal";
pub(crate) const TOOLTIP_OFF: &str = "Set a goal: keep going until it\u{2019}s done";
pub(crate) const TOOLTIP_ON: &str =
    "This message becomes the session\u{2019}s goal. Click to turn it off";

fn chip_badge() -> crate::badges::MessageBadge {
    crate::badges::MessageBadge {
        icon: icons::GOAL_TARGET,
        label: CHIP_LABEL.into(),
        details: Vec::new(),
    }
}

/// The `Goal` call that sets `text` as `chat_id`'s goal.
pub(crate) fn set_params(chat_id: &str, text: &str) -> serde_json::Value {
    serde_json::json!({
        "chatId": chat_id,
        "action": GoalAction::Set {
            text: text.to_owned(),
            max_turns: None,
            max_minutes: None,
        },
    })
}

/// What a goal that fails to set gives back to the draft it came from.
struct Restore {
    key: String,
    text: String,
    /// It was armed with the button, so the chip comes back too.
    armed: bool,
}

/// The buttons a goal's strip offers, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StripButton {
    Pause,
    Resume,
    Achieve,
    Clear,
}

impl StripButton {
    fn label(self) -> &'static str {
        match self {
            Self::Pause => "Pause",
            Self::Resume => "Resume",
            Self::Achieve => "Mark achieved",
            Self::Clear => "Clear",
        }
    }

    fn action(self) -> GoalAction {
        match self {
            Self::Pause => GoalAction::Pause,
            Self::Resume => GoalAction::Resume,
            Self::Achieve => GoalAction::Achieve,
            Self::Clear => GoalAction::Clear,
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Pause => "goal-strip-pause",
            Self::Resume => "goal-strip-resume",
            Self::Achieve => "goal-strip-achieve",
            Self::Clear => "goal-strip-clear",
        }
    }
}

/// What the strip says.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct StripCopy {
    pub headline: String,
    pub detail: String,
    pub buttons: Vec<StripButton>,
}

pub(crate) fn strip_copy(goal: &SessionGoal, now: DateTime<Utc>) -> StripCopy {
    let turns = match goal.turns_used {
        1 => format!("1 of {} turns", goal.max_turns),
        n => format!("{n} of {} turns", goal.max_turns),
    };
    let progress = format!("{} \u{b7} {turns}", span(goal.elapsed(now)));
    match goal.status {
        GoalStatus::Active => StripCopy {
            headline: goal.text.clone(),
            detail: format!("Working on it \u{b7} {progress}"),
            buttons: vec![StripButton::Pause, StripButton::Achieve, StripButton::Clear],
        },
        GoalStatus::Paused => {
            let why = goal
                .reason
                .map_or("you paused it", |reason| reason.describe());
            let detail = match goal.summary.as_deref() {
                Some(summary) => format!("Paused: {why} \u{b7} \u{201c}{summary}\u{201d}"),
                None => format!("Paused: {why} \u{b7} {progress}"),
            };
            StripCopy {
                headline: goal.text.clone(),
                detail,
                buttons: vec![
                    StripButton::Resume,
                    StripButton::Achieve,
                    StripButton::Clear,
                ],
            }
        }
        GoalStatus::Achieved => StripCopy {
            headline: goal.text.clone(),
            detail: match goal.summary.as_deref() {
                Some(summary) => format!("Achieved \u{b7} {summary}"),
                None => format!("Achieved \u{b7} {progress}"),
            },
            buttons: vec![StripButton::Clear],
        },
    }
}

impl Composer {
    /// The selected session's goal, if it has one.
    fn session_goal(&self, cx: &gpui::App) -> Option<SessionGoal> {
        let state = self.state.read(cx);
        let chat = state.selected_chat_row()?;
        state
            .sidebar_preferences
            .goals
            .iter()
            .find(|goal| goal.session_id == chat.id)
            .cloned()
    }

    /// Whether the strip is up, for the trays stacked around it.
    pub(crate) fn has_goal_strip(&self, cx: &gpui::App) -> bool {
        self.session_goal(cx).is_some()
    }

    /// Whether the selected session can take a goal: one the person owns,
    /// with none yet.
    fn can_set_goal(&self, cx: &gpui::App) -> bool {
        let state = self.state.read(cx);
        state
            .selected_chat_row()
            .is_some_and(|chat| chat.parent_chat_id.is_none() && !chat.archived)
            && !self.has_goal_strip(cx)
    }

    /// Ask the session's host to act on its goal. What it did comes back on
    /// the registry.
    pub(crate) fn goal_action(&mut self, action: GoalAction, cx: &mut Context<Self>) {
        self.goal_action_restoring(action, None, cx);
    }

    fn goal_action_restoring(
        &mut self,
        action: GoalAction,
        restore: Option<Restore>,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let (Some(engine), Some(chat)) = (state.engine().cloned(), state.selected_chat_row())
        else {
            return;
        };
        let what = match action {
            GoalAction::Set { .. } => "set the goal",
            GoalAction::Pause => "pause the goal",
            GoalAction::Resume => "resume the goal",
            GoalAction::Achieve => "mark the goal achieved",
            GoalAction::Clear => "clear the goal",
            GoalAction::Report { .. } => "update the goal",
        };
        let params = serde_json::json!({
            "chatId": chat.id,
            "action": action,
            "targetDeviceId": chat.device_id,
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = engine.client().call(methods::GOAL, params).await {
                let message = crate::user_error::rpc(what, &error);
                this.update(cx, |composer, cx| {
                    composer.failure = Some(message.into());
                    if let Some(restore) = restore {
                        composer.restore_goal(restore, cx);
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// `/goal <text>` was submitted: set it, and empty the composer.
    pub(crate) fn submit_goal(&mut self, text: &str, cx: &mut Context<Self>) {
        let refusal = match self.state.read(cx).selected_chat_row() {
            None => Some(NO_SESSION),
            Some(chat) if chat.parent_chat_id.is_some() => Some(SIDE_CHAT),
            Some(_) if text.is_empty() => Some(MISSING_TEXT),
            Some(_) => None,
        };
        if let Some(refusal) = refusal {
            self.failure = Some(refusal.into());
            cx.notify();
            return;
        }
        let restore = Restore {
            key: self.current_key.clone(),
            text: format!("/goal {text}"),
            armed: false,
        };
        self.set_goal_now(text, restore, cx);
    }

    fn set_goal_now(&mut self, text: &str, restore: Restore, cx: &mut Context<Self>) {
        self.goal_action_restoring(
            GoalAction::Set {
                text: text.to_owned(),
                max_turns: None,
                max_minutes: None,
            },
            Some(restore),
            cx,
        );
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.failure = None;
        cx.notify();
    }

    /// A goal that didn't set: its words and chip go back to the draft, if
    /// that draft is still on screen and empty.
    fn restore_goal(&mut self, restore: Restore, cx: &mut Context<Self>) {
        if restore.armed {
            self.goal_mode.insert(restore.key.clone());
        }
        if self.current_key == restore.key && self.input.read(cx).text().is_empty() {
            self.input
                .update(cx, |input, cx| input.set_text(restore.text, cx));
        }
    }

    /// Whether the message being written here becomes a goal.
    pub fn goal_armed(&self) -> bool {
        self.goal_mode.contains(&self.current_key)
    }

    /// Arm or disarm Goal for the message being written here.
    pub fn set_goal_mode(&mut self, on: bool, cx: &mut Context<Self>) {
        let key = self.current_key.clone();
        let changed = if on {
            self.goal_mode.insert(key)
        } else {
            self.goal_mode.remove(&key)
        };
        if changed {
            cx.notify();
        }
    }

    /// Whether Goal can be armed here: on the new-session canvas, or on a
    /// session that can take a goal, and not while editing a queued or sent
    /// message (those saves don't go through the send).
    pub(crate) fn goal_available(&self, cx: &gpui::App) -> bool {
        if self.editing_queued.is_some() || self.message_edit.is_some() {
            return false;
        }
        self.state.read(cx).selected_chat.is_none() || self.can_set_goal(cx)
    }

    /// Whether the chip row carries the "Goal" chip; its height counts it.
    pub(crate) fn goal_chip_shown(&self, cx: &gpui::App) -> bool {
        self.goal_armed() && self.goal_available(cx)
    }

    /// Enter with Goal armed on an open session: set the words as its goal.
    /// `false` when Goal isn't armed here, there's nothing typed, or the
    /// draft leads with a command (that goes out as typed and the chip
    /// waits, as Debug does).
    pub(crate) fn submit_armed_goal(&mut self, typed: &str, cx: &mut Context<Self>) -> bool {
        if !self.goal_armed()
            || self.state.read(cx).selected_chat.is_none()
            || !self.goal_available(cx)
            || crate::composer::debug_mode::leads_with_command(typed)
        {
            return false;
        }
        let text = crate::composer::expand_paste_cards(typed).trim().to_owned();
        if text.is_empty() {
            return false;
        }
        let key = self.current_key.clone();
        self.goal_mode.remove(&key);
        let restore = Restore {
            key,
            text: typed.to_owned(),
            armed: true,
        };
        self.set_goal_now(&text, restore, cx);
        true
    }

    /// The goal a new session's first message also sets, taken from the
    /// armed draft `key` (the send hands the chip back if it fails).
    pub(crate) fn take_goal_mode(&mut self, key: &str, text: &str) -> Option<String> {
        if crate::composer::debug_mode::leads_with_command(text) {
            return None;
        }
        let goal = text.trim();
        if goal.is_empty() || !self.goal_mode.remove(key) {
            return None;
        }
        Some(goal.to_owned())
    }

    /// The "Goal" chip for the composer's chip row, while armed.
    pub(crate) fn render_goal_chip(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.goal_chip_shown(cx) {
            return None;
        }
        Some(
            crate::badges::render("composer-goal-chip", &chip_badge(), theme)
                .debug_selector(|| "composer-goal-chip".into())
                .cursor_pointer()
                .tooltip(crate::settings::widgets::text_tooltip(TOOLTIP_ON))
                .on_click(cx.listener(|this, _, _, cx| this.set_goal_mode(false, cx)))
                .into_any_element(),
        )
    }

    /// The target button beside the attachment button: arms Goal for this
    /// draft, tinted while it is armed.
    pub(crate) fn render_goal_button(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.goal_available(cx) {
            return None;
        }
        let on = self.goal_armed();
        let theme = Theme::of(cx).clone();
        Some(
            div()
                .id("composer-goal")
                .debug_selector(|| "composer-goal".into())
                .size(px(28.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .when(on, |el| el.bg(theme.accent.opacity(0.16)))
                .hover(move |style| {
                    style.bg(if on {
                        theme.accent.opacity(0.24)
                    } else {
                        crate::theme::ink(0.10)
                    })
                })
                .role(gpui::Role::Button)
                .aria_label(BUTTON_LABEL)
                .tab_index(0)
                .focus_visible(move |style| style.border_1().border_color(theme.accent))
                .tooltip(crate::settings::widgets::text_tooltip(if on {
                    TOOLTIP_ON
                } else {
                    TOOLTIP_OFF
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_goal_mode(!on, cx);
                    let focus = gpui::Focusable::focus_handle(this.input.read(cx), cx);
                    window.focus(&focus, cx);
                }))
                .child(icon(icons::GOAL_TARGET).size(px(17.0)).text_color(if on {
                    theme.accent
                } else {
                    theme.text_muted
                }))
                .into_any_element(),
        )
    }

    /// The strip, one step narrower than the queue tray when it stacks above
    /// one.
    pub(crate) fn render_goal_strip(
        &mut self,
        above_queue: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let goal = self.session_goal(cx)?;
        let copy = strip_copy(&goal, Utc::now());
        let theme = Theme::of(cx).clone();
        let accent = theme.accent;
        let buttons = copy.buttons.iter().map(|&button| {
            let selector = button.selector();
            let base = popover::btn_ghost(&theme, button.label(), selector)
                .id(selector)
                .debug_selector(move || selector.into())
                .role(gpui::Role::Button)
                .tab_index(0)
                .focus_visible(move |style| style.bg(accent.opacity(0.14)))
                .flex_none()
                .py(px(4.0));
            // Outlined, not filled, like the usage-limit strip: the
            // composer's frost sits right below this tray.
            let base = if matches!(button, StripButton::Resume | StripButton::Pause) {
                base.border_1()
                    .border_color(theme.border_strong)
                    .text_color(theme.text)
            } else {
                base
            };
            base.on_click(cx.listener(move |this, _, _, cx| {
                this.goal_action(button.action(), cx);
            }))
            .into_any_element()
        });
        let tint = match goal.status {
            GoalStatus::Active => theme.accent,
            GoalStatus::Paused => theme.text_muted,
            GoalStatus::Achieved => theme.success,
        };
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(SharedString::from(copy.headline)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(copy.detail)),
            );
        let row = div()
            .debug_selector(|| "goal-strip".into())
            .min_h(px(ROW_HEIGHT))
            .pl(px(8.0))
            .pr(px(2.0))
            .mb(px(4.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                icon(icons::GOAL_TARGET)
                    .flex_none()
                    .size(px(15.0))
                    .text_color(tint),
            )
            .child(text)
            .children(buttons);
        let surface = crate::queue::queue_panel_surface(&theme, cx.has_active_drag()).child(row);
        let inset = if above_queue {
            SIDE_INSET * 2.0
        } else {
            SIDE_INSET
        };
        Some(
            div()
                .mx(px(inset))
                // Cancel the column gap and tuck behind what follows.
                .mb(px(-(Theme::SPACE_SM + QUEUE_COMPOSER_OVERLAP)))
                .child(crate::frost::frosted(
                    crate::queue::PANEL_RADIUS,
                    crate::frost::MENU_BLUR,
                    surface,
                ))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::goals::GoalPause;

    fn at(minutes: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap() + chrono::Duration::minutes(minutes)
    }

    fn goal() -> SessionGoal {
        SessionGoal::new("c", "Make every test pass", None, None, at(0))
    }

    #[test]
    fn the_command_is_recognized_and_nothing_else_is() {
        assert_eq!(command_text("/goal make it fast"), Some("make it fast"));
        assert_eq!(command_text("/goal   \n ship  "), Some("ship"));
        assert_eq!(command_text("/goal"), Some(""));
        assert_eq!(command_text("/goals are nice"), None);
        assert_eq!(command_text("set a /goal"), None);
        assert_eq!(command_text(" /goal x"), None, "indented is literal");
    }

    #[test]
    fn an_active_goal_shows_time_and_turns_and_can_be_paused() {
        let mut goal = goal();
        goal.turns_used = 3;
        let copy = strip_copy(&goal, at(42));
        assert_eq!(copy.headline, "Make every test pass");
        assert_eq!(
            copy.detail,
            "Working on it \u{b7} 42 min \u{b7} 3 of 20 turns"
        );
        assert_eq!(
            copy.buttons,
            [StripButton::Pause, StripButton::Achieve, StripButton::Clear]
        );
    }

    #[test]
    fn a_paused_goal_says_why_and_its_clock_stands_still() {
        let mut goal = goal();
        goal.turns_used = 1;
        goal.pause(GoalPause::UserMessage, at(5));
        let copy = strip_copy(&goal, at(500));
        assert_eq!(
            copy.detail,
            "Paused: you sent a message \u{b7} 5 min \u{b7} 1 of 20 turns"
        );
        assert_eq!(copy.buttons[0], StripButton::Resume);

        goal.summary = Some("I need the staging token".into());
        goal.pause(GoalPause::Blocked, at(6));
        assert_eq!(
            strip_copy(&goal, at(7)).detail,
            "Paused: the agent is blocked \u{b7} \u{201c}I need the staging token\u{201d}"
        );
    }

    #[test]
    fn an_achieved_goal_shows_what_the_agent_said_and_only_clears() {
        let mut goal = goal();
        goal.achieve(Some("All 214 tests pass.".into()), at(80));
        let copy = strip_copy(&goal, at(90));
        assert_eq!(copy.detail, "Achieved \u{b7} All 214 tests pass.");
        assert_eq!(copy.buttons, [StripButton::Clear]);
        goal.summary = None;
        assert_eq!(
            strip_copy(&goal, at(90)).detail,
            "Achieved \u{b7} 1 h 20 min \u{b7} 0 of 20 turns"
        );
    }

    #[test]
    fn every_pause_reason_reads_as_a_sentence() {
        for reason in [
            GoalPause::TurnBudget,
            GoalPause::TimeBudget,
            GoalPause::UserMessage,
            GoalPause::Stopped,
            GoalPause::Failed,
            GoalPause::TimedOut,
            GoalPause::PlanMode,
            GoalPause::Blocked,
            GoalPause::NoProgress,
            GoalPause::Restarted,
            GoalPause::Paused,
            GoalPause::Other,
        ] {
            let text = reason.describe();
            assert!(!text.contains('\''), "{reason:?}: curly apostrophes only");
            assert!(text.chars().next().unwrap().is_lowercase() || text.starts_with("Halterio"));
        }
    }
}
