//! The strip in the composer dock when a plan limit stopped the chat's turn
//! (docs/design/quality-of-life.md, Q8): what is going to happen, and Cancel
//! and Resume now.
//!
//! The wait belongs to the chat's host and arrives on its session row, so this
//! reads the same for a session on another machine, and the buttons go to that
//! host. The first half is pure, so the wording is tested without a window.

use chrono::{DateTime, Local, Utc};
use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*, px};
use halterio_proto::limit_resume::{
    LimitResumeAction, LimitWait, LimitWaitState, MAX_RESUMES, believable_reset,
};
use halterio_rpc::methods;

use crate::composer::{Composer, QUEUE_COMPOSER_OVERLAP};
use crate::icons::{self, icon};
use crate::popover;
use crate::theme::Theme;

const SIDE_INSET: f32 = 16.0;
const ROW_HEIGHT: f32 = 36.0;

/// A moment for a sentence: "at 2:05 PM", "Thu at 2:05 PM", "Nov 30 at 2:05 PM".
/// Rounds up, so "Resumes at" is never early.
fn moment(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let until = at.signed_duration_since(now).num_hours();
    let at = at
        .checked_add_signed(chrono::Duration::seconds(59))
        .unwrap_or(at)
        .with_timezone(&Local);
    if until < 22 {
        format!("{}", at.format("at %-I:%M %p"))
    } else if until < 24 * 7 {
        format!("{}", at.format("%a at %-I:%M %p"))
    } else {
        format!("{}", at.format("%b %-d at %-I:%M %p"))
    }
}

/// What the strip says.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct StripCopy {
    pub headline: &'static str,
    pub detail: String,
    /// The word for dropping it: Cancel when something would have happened.
    pub dismiss: &'static str,
}

pub(crate) fn strip_copy(wait: LimitWait, now: DateTime<Utc>) -> StripCopy {
    // Rows arrive from peers: a time the host should never have kept is none.
    let resets_at = wait
        .resets_at
        .filter(|at| *at <= now || believable_reset(*at, now));
    match (wait.state, resets_at) {
        (LimitWaitState::Waiting, Some(at)) if at <= now => StripCopy {
            headline: "Usage limit reached",
            detail: "Resuming\u{2026}".into(),
            dismiss: "Cancel",
        },
        (LimitWaitState::Waiting, Some(at)) => StripCopy {
            headline: "Usage limit reached",
            detail: format!("Resumes {}", moment(at, now)),
            dismiss: "Cancel",
        },
        // Only ever an old host's or a hand-edited row: there's no time to show.
        (LimitWaitState::Waiting | LimitWaitState::NoResetTime, _) => StripCopy {
            headline: "Usage limit reached",
            detail: "This provider gave no reset time".into(),
            dismiss: "Dismiss",
        },
        (LimitWaitState::GaveUp, Some(at)) if at > now => StripCopy {
            headline: "Still limited",
            detail: format!(
                "Stopped after {MAX_RESUMES} automatic resumes. Resets {}",
                moment(at, now)
            ),
            dismiss: "Dismiss",
        },
        (LimitWaitState::GaveUp, _) => StripCopy {
            headline: "Still limited",
            detail: format!("Stopped after {MAX_RESUMES} automatic resumes"),
            dismiss: "Dismiss",
        },
        (LimitWaitState::Overdue, _) => StripCopy {
            headline: "The usage limit has reset",
            detail: "Not resumed: its host was off when it did".into(),
            dismiss: "Dismiss",
        },
        (LimitWaitState::Failed, _) => StripCopy {
            headline: "Couldn\u{2019}t resume",
            detail: "The turn could not start again".into(),
            dismiss: "Dismiss",
        },
    }
}

impl Composer {
    fn limit_wait(&self, cx: &gpui::App) -> Option<LimitWait> {
        let state = self.state.read(cx);
        let chat = state.selected_chat_row()?;
        state
            .sessions
            .iter()
            .find(|session| session.chat_id == chat.id)?
            .last_turn_outcome?
            .limit
    }

    /// Whether the strip is up, for the trays stacked around it.
    pub(crate) fn has_limit_strip(&self, cx: &gpui::App) -> bool {
        self.limit_wait(cx).is_some()
    }

    /// Ask the chat's host to act. What it did comes back on the session row.
    fn limit_resume_action(&mut self, action: LimitResumeAction, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (Some(engine), Some(chat)) = (state.engine().cloned(), state.selected_chat_row())
        else {
            return;
        };
        let params = serde_json::json!({
            "chatId": chat.id,
            "action": action,
            "targetDeviceId": chat.device_id,
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = engine.client().call(methods::LIMIT_RESUME, params).await {
                let message = crate::user_error::rpc("do that", &error);
                this.update(cx, |composer, cx| {
                    composer.failure = Some(message.into());
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// The strip, one step narrower than the queue tray when it stacks above
    /// one. The stopped turn goes before anything in the queue.
    pub(crate) fn render_limit_strip(
        &mut self,
        above_queue: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let wait = self.limit_wait(cx)?;
        let copy = strip_copy(wait, Utc::now());
        let theme = Theme::of(cx).clone();
        let accent = theme.accent;
        let dismiss = popover::btn_ghost(&theme, copy.dismiss, "limit-strip-dismiss")
            .id("limit-strip-dismiss")
            .debug_selector(|| "limit-strip-dismiss".into())
            .role(gpui::Role::Button)
            .tab_index(0)
            .focus_visible(move |style| style.bg(accent.opacity(0.14)))
            .flex_none()
            .py(px(4.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.limit_resume_action(LimitResumeAction::Cancel, cx);
            }));
        // Outlined, not filled: the composer's frost sits right below this
        // tray, and a solid button blooms through it.
        let resume = popover::btn_ghost(&theme, "Resume now", "limit-strip-resume")
            .id("limit-strip-resume")
            .debug_selector(|| "limit-strip-resume".into())
            .role(gpui::Role::Button)
            .tab_index(0)
            .focus_visible(move |style| style.bg(accent.opacity(0.14)))
            .flex_none()
            .py(px(4.0))
            .border_1()
            .border_color(theme.border_strong)
            .text_color(theme.text)
            .on_click(cx.listener(|this, _, _, cx| {
                this.limit_resume_action(LimitResumeAction::ResumeNow, cx);
            }));
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_baseline()
            .gap(px(8.0))
            .text_size(crate::typography::ui_rems(13.0))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(copy.headline),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_muted)
                    .child(SharedString::from(copy.detail)),
            );
        let row = div()
            .debug_selector(|| "limit-strip".into())
            .min_h(px(ROW_HEIGHT))
            .pl(px(8.0))
            .pr(px(2.0))
            .mb(px(4.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                icon(icons::CLOCK_CIRCLE)
                    .flex_none()
                    .size(px(14.0))
                    .text_color(theme.text_muted),
            )
            .child(text)
            .child(dismiss)
            .child(resume);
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
    use chrono::TimeZone;

    fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Local
            .with_ymd_and_hms(y, mo, d, h, mi, 0)
            .single()
            .unwrap()
            .with_timezone(&Utc)
    }

    fn wait(state: LimitWaitState, resets_at: Option<DateTime<Utc>>) -> LimitWait {
        LimitWait { resets_at, state }
    }

    #[test]
    fn the_time_says_as_much_as_the_distance_needs() {
        let now = local(2026, 11, 2, 9, 0);
        let copy = |at| strip_copy(wait(LimitWaitState::Waiting, Some(at)), now).detail;
        assert_eq!(copy(local(2026, 11, 2, 14, 5)), "Resumes at 2:05 PM");
        assert_eq!(copy(local(2026, 11, 5, 14, 5)), "Resumes Thu at 2:05 PM");
        assert_eq!(
            copy(local(2026, 11, 30, 14, 5)),
            "Resumes Nov 30 at 2:05 PM"
        );
    }

    #[test]
    fn resumes_at_is_never_early() {
        let now = local(2026, 11, 2, 9, 0);
        let at = local(2026, 11, 2, 14, 5) + chrono::Duration::seconds(1);
        let detail = strip_copy(wait(LimitWaitState::Waiting, Some(at)), now).detail;
        assert_eq!(detail, "Resumes at 2:06 PM");
    }

    #[test]
    fn without_a_reset_time_no_time_is_shown_or_implied() {
        let now = local(2026, 11, 2, 9, 0);
        for state in [
            LimitWaitState::NoResetTime,
            LimitWaitState::Waiting,
            LimitWaitState::GaveUp,
            LimitWaitState::Overdue,
            LimitWaitState::Failed,
        ] {
            let copy = strip_copy(wait(state, None), now);
            assert!(
                !copy.detail.contains(" at ")
                    && !copy
                        .detail
                        .contains(|c: char| c.is_ascii_digit() && c != '3'),
                "{state:?}: {}",
                copy.detail
            );
        }
        assert_eq!(
            strip_copy(wait(LimitWaitState::NoResetTime, None), now).dismiss,
            "Dismiss"
        );
    }

    /// From a peer's row, at chrono's very edge, or milliseconds read as
    /// seconds: nothing to show, and nothing to panic over while drawing.
    #[test]
    fn an_absurd_time_from_a_peer_is_no_time() {
        let now = local(2026, 11, 2, 9, 0);
        for at in [
            DateTime::<Utc>::MAX_UTC,
            DateTime::<Utc>::MAX_UTC - chrono::Duration::seconds(30),
            DateTime::from_timestamp(1_793_637_909_000, 0).unwrap(),
        ] {
            let copy = strip_copy(wait(LimitWaitState::Waiting, Some(at)), now);
            assert_eq!(copy.detail, "This provider gave no reset time", "{at}");
            let copy = strip_copy(wait(LimitWaitState::GaveUp, Some(at)), now);
            assert_eq!(copy.detail, "Stopped after 3 automatic resumes", "{at}");
        }
        let min = strip_copy(
            wait(LimitWaitState::Waiting, Some(DateTime::<Utc>::MIN_UTC)),
            now,
        );
        assert_eq!(min.detail, "Resuming\u{2026}");
    }

    #[test]
    fn a_time_that_passed_on_a_controller_reads_as_under_way() {
        let now = local(2026, 11, 2, 9, 0);
        let at = now - chrono::Duration::minutes(1);
        let copy = strip_copy(wait(LimitWaitState::Waiting, Some(at)), now);
        assert_eq!(copy.detail, "Resuming\u{2026}");
    }

    #[test]
    fn giving_up_says_why_and_counts_right() {
        let now = local(2026, 11, 2, 9, 0);
        let at = local(2026, 11, 2, 14, 5);
        let detail = strip_copy(wait(LimitWaitState::GaveUp, Some(at)), now).detail;
        assert_eq!(
            detail,
            "Stopped after 3 automatic resumes. Resets at 2:05 PM"
        );
    }
}
