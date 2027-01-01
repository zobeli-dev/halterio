//! The row at the foot of the transcript when a turn failed on a provider
//! error and is being retried (IM20, `halterio_proto::turn_retry`): "Retrying
//! in 30 s (2 of 3)" with Retry now and Cancel, and, once the retries ran out,
//! the cause with Retry now and Dismiss. It sits in the composer dock where
//! Q8's usage-limit row sits; a turn has one or the other.
//!
//! The retry belongs to the session's host and arrives on its session row, so
//! this reads the same for a session on another machine, and the buttons go to
//! that host. The first half is pure, so the wording is tested without a window.

use std::cell::RefCell;
use std::collections::HashSet;
use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui::{AnyElement, Context, EntityId, FontWeight, SharedString, Window, div, prelude::*, px};
use halterio_proto::turn_retry::{MAX_RETRIES, TurnRetry, TurnRetryAction, TurnRetryState};
use halterio_rpc::methods;

use crate::composer::{Composer, QUEUE_COMPOSER_OVERLAP};
use crate::icons::{self, icon};
use crate::popover;
use crate::theme::Theme;

const SIDE_INSET: f32 = 16.0;
const ROW_HEIGHT: f32 = 36.0;

/// What the row says.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RowCopy {
    pub headline: String,
    pub detail: String,
    /// The word for dropping it: Cancel while a retry would still happen.
    pub dismiss: &'static str,
    /// Whether the countdown needs the row drawn again in a second.
    pub ticking: bool,
}

/// Seconds left, rounded up so "in 1 s" is never late.
fn seconds_until(at: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    let ms = at.signed_duration_since(now).num_milliseconds();
    (ms + 999).div_euclid(1000)
}

pub(crate) fn row_copy(retry: TurnRetry, now: DateTime<Utc>) -> RowCopy {
    let cause = retry.cause.describe();
    let of = format!("({} of {MAX_RETRIES})", retry.attempt.clamp(1, MAX_RETRIES));
    match retry.state {
        TurnRetryState::Waiting => {
            // Rows arrive from peers: a time an hour off is no countdown.
            let left = retry
                .due_at
                .map(|at| seconds_until(at, now))
                .filter(|left| *left <= 60 * 60);
            match left {
                Some(left) if left > 0 => RowCopy {
                    headline: format!("Retrying in {left} s {of}"),
                    detail: cause.into(),
                    dismiss: "Cancel",
                    ticking: true,
                },
                _ => RowCopy {
                    headline: format!("Retrying\u{2026} {of}"),
                    detail: cause.into(),
                    dismiss: "Cancel",
                    ticking: false,
                },
            }
        }
        TurnRetryState::Retrying => RowCopy {
            headline: format!("Retrying\u{2026} {of}"),
            detail: cause.into(),
            dismiss: "Cancel",
            ticking: false,
        },
        TurnRetryState::GaveUp if retry.attempt >= MAX_RETRIES => RowCopy {
            headline: "Couldn\u{2019}t finish this turn".into(),
            detail: format!("{cause}. Stopped after {MAX_RETRIES} retries."),
            dismiss: "Dismiss",
            ticking: false,
        },
        TurnRetryState::GaveUp => RowCopy {
            headline: "Couldn\u{2019}t finish this turn".into(),
            detail: format!("{cause}. The retry couldn\u{2019}t start."),
            dismiss: "Dismiss",
            ticking: false,
        },
    }
}

thread_local! {
    /// Composers with a countdown redraw already scheduled: one timer each,
    /// however often they render in between.
    static TICKING: RefCell<HashSet<EntityId>> = RefCell::new(HashSet::new());
}

impl Composer {
    fn turn_retry(&self, cx: &gpui::App) -> Option<TurnRetry> {
        let state = self.state.read(cx);
        let chat = state.selected_chat_row()?;
        state
            .sessions
            .iter()
            .find(|session| session.chat_id == chat.id)?
            .last_turn_outcome?
            .retry
    }

    /// Whether the row is up, for the trays stacked around it.
    pub(crate) fn has_retry_strip(&self, cx: &gpui::App) -> bool {
        self.turn_retry(cx).is_some()
    }

    /// Ask the session's host to act. What it did comes back on the row.
    fn turn_retry_action(&mut self, action: TurnRetryAction, cx: &mut Context<Self>) {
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
            if let Err(error) = engine.client().call(methods::TURN_RETRY, params).await {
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

    /// Draw the countdown again in a second.
    fn tick_retry_countdown(&self, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        if !TICKING.with(|ticking| ticking.borrow_mut().insert(id)) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            TICKING.with(|ticking| ticking.borrow_mut().remove(&id));
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// The row, one step narrower than the queue tray when it stacks above
    /// one. The failed turn goes before anything in the queue.
    pub(crate) fn render_retry_strip(
        &mut self,
        above_queue: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let retry = self.turn_retry(cx)?;
        let copy = row_copy(retry, Utc::now());
        if copy.ticking {
            self.tick_retry_countdown(cx);
        }
        let theme = Theme::of(cx).clone();
        let accent = theme.accent;
        let dismiss = popover::btn_ghost(&theme, copy.dismiss, "retry-strip-dismiss")
            .id("retry-strip-dismiss")
            .debug_selector(|| "retry-strip-dismiss".into())
            .role(gpui::Role::Button)
            .tab_index(0)
            .focus_visible(move |style| style.bg(accent.opacity(0.14)))
            .flex_none()
            .py(px(4.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.turn_retry_action(TurnRetryAction::Cancel, cx);
            }));
        // Outlined, not filled, as on the limit row: the composer's frost
        // sits right below this tray.
        let retry_now = (retry.state != TurnRetryState::Retrying).then(|| {
            popover::btn_ghost(&theme, "Retry now", "retry-strip-retry")
                .id("retry-strip-retry")
                .debug_selector(|| "retry-strip-retry".into())
                .role(gpui::Role::Button)
                .tab_index(0)
                .focus_visible(move |style| style.bg(accent.opacity(0.14)))
                .flex_none()
                .py(px(4.0))
                .border_1()
                .border_color(theme.border_strong)
                .text_color(theme.text)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.turn_retry_action(TurnRetryAction::RetryNow, cx);
                }))
        });
        let gave_up = retry.state == TurnRetryState::GaveUp;
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_baseline()
            .gap_x(px(8.0))
            .text_size(crate::typography::ui_rems(13.0))
            .child(
                div()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(SharedString::from(copy.headline)),
            )
            .child(
                div()
                    .min_w_0()
                    .text_color(theme.text_muted)
                    .child(SharedString::from(copy.detail)),
            );
        // Keep the countdown and cause readable. When the chat is narrow
        // (e.g. beside the sidebar), move both actions to the next line.
        let status = div()
            .debug_selector(|| "retry-strip-status".into())
            .flex_grow_1()
            .flex_basis(crate::typography::ui_rems(240.0))
            .min_w_0()
            .flex()
            .items_start()
            .gap(px(8.0))
            .child(
                icon(if gave_up {
                    icons::DANGER_TRIANGLE
                } else {
                    icons::REFRESH
                })
                .flex_none()
                .mt(crate::typography::ui_rems(3.0))
                .size(px(14.0))
                .text_color(if gave_up {
                    theme.danger
                } else {
                    theme.text_muted
                }),
            )
            .child(text);
        let actions = div()
            .min_w_0()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(px(8.0))
            .child(dismiss)
            .children(retry_now);
        let row = div()
            .debug_selector(|| "retry-strip".into())
            .min_h(px(ROW_HEIGHT))
            .pl(px(8.0))
            .pr(px(2.0))
            .mb(px(4.0))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_x(px(8.0))
            .gap_y(px(4.0))
            .child(status)
            .child(actions);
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
    use halterio_proto::turn_retry::TransientCause;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 14, 12, 0, 0).unwrap()
    }

    fn retry(state: TurnRetryState, attempt: u32, in_ms: Option<i64>) -> TurnRetry {
        TurnRetry {
            state,
            attempt,
            due_at: in_ms.map(|ms| now() + chrono::Duration::milliseconds(ms)),
            cause: TransientCause::Overloaded,
        }
    }

    #[test]
    fn a_waiting_retry_counts_down_and_says_which_it_is() {
        let copy = row_copy(retry(TurnRetryState::Waiting, 2, Some(30_000)), now());
        assert_eq!(copy.headline, "Retrying in 30 s (2 of 3)");
        assert_eq!(copy.detail, "The provider is overloaded");
        assert_eq!(copy.dismiss, "Cancel");
        assert!(copy.ticking);
        // Rounded up: never "in 0 s" while there is time left.
        let copy = row_copy(retry(TurnRetryState::Waiting, 1, Some(200)), now());
        assert_eq!(copy.headline, "Retrying in 1 s (1 of 3)");
    }

    #[test]
    fn a_retry_due_or_under_way_reads_as_under_way() {
        for copy in [
            row_copy(retry(TurnRetryState::Waiting, 3, Some(-1_000)), now()),
            row_copy(retry(TurnRetryState::Retrying, 3, None), now()),
            row_copy(retry(TurnRetryState::Waiting, 3, None), now()),
        ] {
            assert_eq!(copy.headline, "Retrying\u{2026} (3 of 3)");
            assert!(!copy.ticking);
        }
    }

    #[test]
    fn a_time_from_a_peer_far_off_is_no_countdown() {
        let copy = row_copy(
            retry(TurnRetryState::Waiting, 1, Some(5 * 60 * 60 * 1000)),
            now(),
        );
        assert_eq!(copy.headline, "Retrying\u{2026} (1 of 3)");
    }

    #[test]
    fn giving_up_names_the_cause() {
        let copy = row_copy(retry(TurnRetryState::GaveUp, 3, None), now());
        assert_eq!(copy.headline, "Couldn\u{2019}t finish this turn");
        assert_eq!(
            copy.detail,
            "The provider is overloaded. Stopped after 3 retries."
        );
        assert_eq!(copy.dismiss, "Dismiss");
        let copy = row_copy(retry(TurnRetryState::GaveUp, 1, None), now());
        assert_eq!(
            copy.detail,
            "The provider is overloaded. The retry couldn\u{2019}t start."
        );
    }
}
