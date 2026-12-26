//! "Pick a time…" on the Snooze page (docs/design/inbox.md, T1): a day and a
//! time, stepped with arrows, for a snooze none of the presets fits. It starts
//! at tomorrow at the hour the Tomorrow preset uses and refuses a time that
//! has passed. A pick writes the same `snooze:<chatId>` row as a preset, so
//! other devices need nothing new, and with several sessions selected (T7) it
//! snoozes all of them. Send later (IM14) uses the same picker for a
//! message's time: [`SnoozePick`] and [`pick_steppers`].

use super::sidebar_snooze::{TOMORROW_HOUR, wake_label};
use super::*;
use chrono::{Datelike, Duration as ChronoDuration, Local, NaiveDate, NaiveTime, TimeZone};
use gpui::{Div, Stateful};

/// Minutes move in quarter hours.
pub(super) const MINUTE_STEP: u32 = 15;
/// How far ahead the day can go.
const MAX_DAYS_AHEAD: i64 = 365;

/// The day and time being picked, in the person's time zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SnoozePick {
    pub date: NaiveDate,
    pub hour: u32,
    pub minute: u32,
}

/// Why a pick can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickRefusal {
    /// The time is now or earlier.
    Past,
    /// The clocks skip that time (a daylight saving change).
    Skipped,
}

impl PickRefusal {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Past => "That time has passed",
            Self::Skipped => "That time doesn’t exist here",
        }
    }
}

impl SnoozePick {
    /// Tomorrow at the hour the Tomorrow preset uses.
    pub(crate) fn starting(now: DateTime<Local>) -> Self {
        let today = now.date_naive();
        Self {
            date: today.succ_opt().unwrap_or(today),
            hour: TOMORROW_HOUR,
            minute: 0,
        }
    }

    /// Move the day, never before today or more than a year ahead.
    pub(crate) fn step_day(&mut self, days: i64, now: DateTime<Local>) {
        let today = now.date_naive();
        let last = today + ChronoDuration::days(MAX_DAYS_AHEAD);
        self.date = (self.date + ChronoDuration::days(days)).clamp(today, last);
    }

    /// Move the hour, wrapping around midnight without changing the day.
    pub(crate) fn step_hour(&mut self, hours: i32) {
        self.hour = (self.hour as i32 + hours).rem_euclid(24) as u32;
    }

    /// Move the minutes by quarter hours, wrapping within the hour.
    pub(crate) fn step_minute(&mut self, steps: i32) {
        let minute = self.minute as i32 - (self.minute % MINUTE_STEP) as i32;
        self.minute = (minute + steps * MINUTE_STEP as i32).rem_euclid(60) as u32;
    }

    /// The moment picked, or why it can't be used.
    pub(crate) fn check(&self, now: DateTime<Local>) -> Result<DateTime<Local>, PickRefusal> {
        let time =
            NaiveTime::from_hms_opt(self.hour, self.minute, 0).ok_or(PickRefusal::Skipped)?;
        let until = Local
            .from_local_datetime(&self.date.and_time(time))
            .earliest()
            .ok_or(PickRefusal::Skipped)?;
        if until <= now {
            return Err(PickRefusal::Past);
        }
        Ok(until)
    }

    /// The day as the stepper shows it: Today, Tomorrow, or `Fri, Nov 20`.
    pub(crate) fn day_label(&self, now: DateTime<Local>) -> String {
        let today = now.date_naive();
        if self.date == today {
            "Today".into()
        } else if Some(self.date) == today.succ_opt() {
            "Tomorrow".into()
        } else if self.date.year() == today.year() {
            self.date.format("%a, %b %-d").to_string()
        } else {
            self.date.format("%a, %b %-d, %Y").to_string()
        }
    }
}

/// One arrow button of a stepper.
fn step_button(
    theme: &Theme,
    id: SharedString,
    glyph: &'static str,
    enabled: bool,
) -> Stateful<Div> {
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .flex_none()
        .size(px(22.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(|style| style.bg(crate::theme::card_selected_bg()))
        })
        .when(!enabled, |el| el.opacity(0.35))
        .child(icon(glyph).size(px(12.0)).text_color(theme.text_muted))
}

/// One arrow press on the picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickStep {
    Day(i64),
    Hour(i32),
    Minute(i32),
}

impl PickStep {
    pub(crate) fn apply(self, pick: &mut SnoozePick) {
        match self {
            Self::Day(days) => pick.step_day(days, Local::now()),
            Self::Hour(hours) => pick.step_hour(hours),
            Self::Minute(steps) => pick.step_minute(steps),
        }
    }
}

/// The picker's Day and Time rows, for any view: `on_step` gets each arrow
/// press. Element ids start with `prefix` (`{prefix}-day-earlier`, …).
pub(crate) fn pick_steppers<V: 'static>(
    pick: SnoozePick,
    theme: &Theme,
    prefix: &'static str,
    cx: &mut Context<V>,
    on_step: impl Fn(&mut V, PickStep, &mut Context<V>) + Clone + 'static,
) -> [Div; 2] {
    let now = Local::now();
    let label = |text: &'static str| {
        div()
            .w(px(40.0))
            .flex_none()
            .text_color(theme.text_muted)
            .child(SharedString::from(text))
    };
    let value = |text: String, width: f32| {
        div()
            .w(px(width))
            .flex_none()
            .flex()
            .justify_center()
            .text_color(theme.text)
            .child(SharedString::from(text))
    };
    let row = || {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .px(px(8.0))
            .py(px(3.0))
            .text_size(crate::typography::ui_rems(13.0))
    };
    let stepper = |name: &str, glyph: &'static str, enabled: bool, step: PickStep| {
        let on_step = on_step.clone();
        step_button(theme, format!("{prefix}-{name}").into(), glyph, enabled).on_click(
            cx.listener(move |this, _, _, cx| on_step(this, step, cx)),
        )
    };

    let mut earlier = pick;
    earlier.step_day(-1, now);
    let mut later = pick;
    later.step_day(1, now);
    let day = row()
        .child(label("Day"))
        .child(stepper(
            "day-earlier",
            icons::ALT_ARROW_LEFT,
            earlier != pick,
            PickStep::Day(-1),
        ))
        .child(
            div()
                .flex_1()
                .flex()
                .justify_center()
                .child(pick.day_label(now)),
        )
        .child(stepper(
            "day-later",
            icons::ALT_ARROW_RIGHT,
            later != pick,
            PickStep::Day(1),
        ));
    let time = row()
        .child(label("Time"))
        .child(stepper(
            "hour-earlier",
            icons::ALT_ARROW_LEFT,
            true,
            PickStep::Hour(-1),
        ))
        .child(value(pick.hour.to_string(), 22.0))
        .child(stepper(
            "hour-later",
            icons::ALT_ARROW_RIGHT,
            true,
            PickStep::Hour(1),
        ))
        .child(div().flex_none().text_color(theme.text_faint).child(":"))
        .child(stepper(
            "minute-earlier",
            icons::ALT_ARROW_LEFT,
            true,
            PickStep::Minute(-1),
        ))
        .child(value(format!("{:02}", pick.minute), 22.0))
        .child(stepper(
            "minute-later",
            icons::ALT_ARROW_RIGHT,
            true,
            PickStep::Minute(1),
        ));
    [day, time]
}

impl Shell {
    /// Open the picker from the Snooze page.
    pub(super) fn open_snooze_pick(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = self.chat_menu.open_mut() {
            menu.page = ChatMenuPage::SnoozePick(SnoozePick::starting(Local::now()));
            cx.notify();
        }
    }

    fn update_snooze_pick(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut SnoozePick)) {
        if let Some(menu) = self.chat_menu.open_mut()
            && let ChatMenuPage::SnoozePick(pick) = &mut menu.page
        {
            change(pick);
            cx.notify();
        }
    }

    /// Snooze with the picked time: the session the menu is for, or every
    /// selected one. A time that has passed by now changes nothing.
    pub(super) fn confirm_snooze_pick(
        &mut self,
        chat_id: String,
        bulk: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(ChatMenuPage::SnoozePick(pick)) = self.chat_menu.as_open().map(|menu| menu.page)
        else {
            return;
        };
        let Ok(until) = pick.check(Local::now()) else {
            cx.notify();
            return;
        };
        if bulk {
            self.snooze_bulk_ids(until.timestamp_millis(), cx);
        } else {
            self.snooze_chat(chat_id, Some(until), cx);
        }
    }

    /// The Snooze page's last row.
    pub(super) fn render_snooze_pick_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        popover::menu_row(theme, false, "chat-menu-snooze-pick")
            .id("chat-menu-snooze-pick")
            .debug_selector(|| "chat-menu-snooze-pick".into())
            .on_click(cx.listener(|this, _, _, cx| this.open_snooze_pick(cx)))
            .child(div().flex_1().child(SharedString::from("Pick a time…")))
            .child(
                icon(icons::ALT_ARROW_RIGHT)
                    .size(px(12.0))
                    .text_color(theme.text_faint),
            )
            .into_any_element()
    }

    /// The picker page: a back row, the day and time steppers, and what
    /// the snooze comes to, or why it can't.
    pub(super) fn render_snooze_pick_page(
        &self,
        menu: gpui::Div,
        chat_id: &str,
        bulk: bool,
        pick: SnoozePick,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let now = Local::now();
        let back = popover::menu_row(theme, false, "chat-menu-snooze-pick-back")
            .id("chat-menu-snooze-pick-back")
            .debug_selector(|| "chat-menu-snooze-pick-back".into())
            .text_color(theme.text_muted)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(menu) = this.chat_menu.open_mut() {
                    menu.page = ChatMenuPage::Snooze;
                    cx.notify();
                }
            }))
            .child(
                icon(icons::ALT_ARROW_LEFT)
                    .size(px(12.0))
                    .text_color(theme.text_faint),
            )
            .child(SharedString::from("Pick a time"));

        let [day, time] = pick_steppers(
            pick,
            theme,
            "snooze-pick",
            cx,
            |this: &mut Self, step: PickStep, cx: &mut Context<Self>| {
                this.update_snooze_pick(cx, |pick| step.apply(pick))
            },
        );

        let checked = pick.check(now);
        let summary = match checked {
            Ok(until) => div()
                .text_color(theme.text_faint)
                .child(SharedString::from(format!(
                    "Until {}",
                    wake_label(until, now)
                ))),
            Err(refusal) => div()
                .debug_selector(|| "snooze-pick-refused".into())
                .text_color(theme.danger)
                .child(SharedString::from(refusal.message())),
        };
        let id = chat_id.to_owned();
        let confirm = popover::btn_primary(theme, "Snooze")
            .id("snooze-pick-confirm")
            .debug_selector(|| "snooze-pick-confirm".into())
            .when(checked.is_err(), |el| el.opacity(0.4).cursor_default())
            .on_click(
                cx.listener(move |this, _, _, cx| this.confirm_snooze_pick(id.clone(), bulk, cx)),
            );
        let footer = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .pt(px(4.0))
            .pb(px(4.0))
            .text_size(crate::typography::ui_rems(12.0))
            .child(div().flex_1().min_w_0().child(summary))
            .child(confirm);

        menu.child(back)
            .child(popover::menu_separator())
            .child(day)
            .child(time)
            .child(popover::menu_separator())
            .child(footer)
    }
}

impl Shell {
    /// Fixture hook: open `chat_id`'s menu (or, with `bulk`, the selection's)
    /// on the picker, `days` after today at `hour`:`minute`.
    pub fn fixture_open_snooze_pick(
        &mut self,
        chat_id: String,
        bulk: Vec<String>,
        days: i64,
        hour: u32,
        minute: u32,
        cx: &mut Context<Self>,
    ) {
        if !bulk.is_empty() {
            self.fixture_select_sessions(bulk.clone(), false, cx);
        }
        let now = Local::now();
        let mut pick = SnoozePick::starting(now);
        pick.date = now.date_naive();
        pick.step_day(days, now);
        pick.hour = hour;
        pick.minute = minute;
        self.chat_menu.open(ChatMenuState {
            chat_id,
            tab: None,
            position: gpui::point(px(120.0), px(260.0)),
            page: ChatMenuPage::SnoozePick(pick),
            bulk,
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    #[test]
    fn starts_tomorrow_at_the_tomorrow_presets_hour() {
        let now = local(2026, 10, 29, 22, 40);
        let pick = SnoozePick::starting(now);
        assert_eq!(pick.date, NaiveDate::from_ymd_opt(2026, 10, 30).unwrap());
        assert_eq!((pick.hour, pick.minute), (TOMORROW_HOUR, 0));
        let tomorrow = super::super::sidebar_snooze::snooze_presets(now)
            .into_iter()
            .find(|preset| preset.label == "Tomorrow")
            .unwrap();
        assert_eq!(pick.check(now), Ok(tomorrow.until));
        assert_eq!(pick.day_label(now), "Tomorrow");
    }

    #[test]
    fn a_time_that_has_passed_is_refused() {
        let now = local(2026, 10, 29, 10, 30);
        let mut pick = SnoozePick::starting(now);
        pick.step_day(-1, now);
        assert_eq!(pick.day_label(now), "Today");
        pick.hour = 10;
        pick.minute = 30;
        assert_eq!(pick.check(now), Err(PickRefusal::Past), "now is not later");
        pick.hour = 9;
        assert_eq!(pick.check(now), Err(PickRefusal::Past));
        pick.step_minute(1);
        pick.hour = 10;
        assert_eq!(pick.minute, 45);
        assert_eq!(pick.check(now), Ok(local(2026, 10, 29, 10, 45)));
    }

    #[test]
    fn the_day_stays_between_today_and_a_year_ahead() {
        let now = local(2026, 10, 29, 10, 30);
        let mut pick = SnoozePick::starting(now);
        pick.step_day(-5, now);
        assert_eq!(pick.date, now.date_naive());
        pick.step_day(400, now);
        assert_eq!(
            pick.date,
            now.date_naive() + ChronoDuration::days(MAX_DAYS_AHEAD)
        );
        pick.step_day(-1, now);
        assert_eq!(pick.day_label(now), "Thu, Oct 28, 2027");
    }

    #[test]
    fn hours_and_minutes_wrap_without_moving_the_day() {
        let now = local(2026, 10, 29, 10, 30);
        let mut pick = SnoozePick::starting(now);
        let day = pick.date;
        pick.hour = 23;
        pick.step_hour(1);
        assert_eq!((pick.date, pick.hour), (day, 0));
        pick.step_hour(-1);
        assert_eq!(pick.hour, 23);
        pick.minute = 50;
        pick.step_minute(1);
        assert_eq!(pick.minute, 0, "an odd minute snaps to the quarter first");
        pick.step_minute(-1);
        assert_eq!(pick.minute, 45);
    }

    mod clicks {
        use super::super::super::panel_interaction_tests::setup;
        use super::super::super::sidebar_selection_tests::{
            accept_mutates, click, command, fake_engine, ids, picked, press, right_click, runtime,
            seed, toasts,
        };
        use super::*;
        use chrono::Timelike;
        use gpui::TestAppContext;

        #[gpui::test]
        fn a_picked_time_snoozes_every_selected_session(cx: &mut TestAppContext) {
            let runtime = runtime();
            let _guard = runtime.enter();
            let (engine, mut requests, replies) = fake_engine();
            let (_dir, shell, cx) = setup(cx);
            seed(&shell, cx, Some(engine));
            click(&shell, cx, "b", command());
            click(&shell, cx, "c", command());
            right_click(&shell, cx, "b");
            press(&shell, cx, "chat-menu-bulk-snooze");
            press(&shell, cx, "chat-menu-snooze-pick");
            assert!(cx.debug_bounds("snooze-pick-confirm").is_some());
            assert!(cx.debug_bounds("snooze-pick-refused").is_none());
            press(&shell, cx, "snooze-pick-day-later");
            press(&shell, cx, "snooze-pick-hour-later");
            assert_eq!(
                picked(&shell, cx),
                ["b", "c"],
                "the picker is still choosing"
            );
            press(&shell, cx, "snooze-pick-confirm");
            let snoozes = accept_mutates(&runtime, &mut requests, &replies, cx);
            assert_eq!(ids(&snoozes), ["b", "c"]);
            let now = Local::now();
            let mut expected = SnoozePick::starting(now);
            expected.step_day(1, now);
            expected.step_hour(1);
            let until = expected.check(now).unwrap().timestamp_millis();
            assert!(
                snoozes
                    .iter()
                    .all(|op| op["op"] == "setChatSnooze" && op["until"] == until)
            );
            assert!(toasts(cx)[0].starts_with("2 sessions snoozed until "));
        }

        #[gpui::test]
        fn a_past_time_writes_nothing(cx: &mut TestAppContext) {
            let runtime = runtime();
            let _guard = runtime.enter();
            let (engine, mut requests, replies) = fake_engine();
            let (_dir, shell, cx) = setup(cx);
            seed(&shell, cx, Some(engine));
            // Today at the start of this hour, which has begun.
            let hour = Local::now().hour();
            shell.update(cx, |shell, cx| {
                shell.fixture_open_snooze_pick("b".into(), Vec::new(), 0, hour, 0, cx)
            });
            assert!(cx.debug_bounds("snooze-pick-refused").is_some());
            press(&shell, cx, "snooze-pick-confirm");
            assert!(accept_mutates(&runtime, &mut requests, &replies, cx).is_empty());
            assert!(
                shell.read_with(cx, |shell, _| shell.chat_menu.as_open().is_some()),
                "the picker stays up to be corrected"
            );
        }
    }
}
