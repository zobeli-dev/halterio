//! Snoozed sessions (docs/design/inbox.md, T1). The session menu's Snooze
//! hides a session from the active list until a time; it waits on the Snoozed
//! shelf above Settled and comes back on its own, near the top of the list
//! (waking counts as activity). A session that asks a question comes back
//! early. Snoozes live in the synced registry, so every device agrees.

use super::sidebar_shelf::{DockedShelf, ShelfRow};
use super::*;
use chrono::{Datelike, Duration as ChronoDuration, Local, NaiveTime, TimeZone, Timelike};

/// The hour the Tomorrow and Next week presets wake at, and the one "Pick a
/// time…" starts at.
pub(crate) const TOMORROW_HOUR: u32 = 9;

/// One choice in the session menu's Snooze page.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SnoozePreset {
    pub label: &'static str,
    pub until: DateTime<Local>,
}

fn at_local(date: chrono::NaiveDate, hour: u32) -> Option<DateTime<Local>> {
    Local
        .from_local_datetime(&date.and_time(NaiveTime::from_hms_opt(hour, 0, 0)?))
        .earliest()
}

/// In an hour, this evening (before 17:00 only), tomorrow morning and next
/// Monday morning, in the person's time zone.
pub(super) fn snooze_presets(now: DateTime<Local>) -> Vec<SnoozePreset> {
    let today = now.date_naive();
    let mut presets = vec![SnoozePreset {
        label: "In 1 hour",
        until: now + ChronoDuration::hours(1),
    }];
    if now.hour() < 17
        && let Some(until) = at_local(today, 18)
    {
        presets.push(SnoozePreset {
            label: "This evening",
            until,
        });
    }
    if let Some(until) = today.succ_opt().and_then(|day| at_local(day, TOMORROW_HOUR)) {
        presets.push(SnoozePreset {
            label: "Tomorrow",
            until,
        });
    }
    // On a Sunday next week starts tomorrow, which "Tomorrow" already offers.
    let to_monday = 7 - i64::from(now.weekday().num_days_from_monday());
    if to_monday > 1
        && let Some(until) = at_local(today + ChronoDuration::days(to_monday), TOMORROW_HOUR)
    {
        presets.push(SnoozePreset {
            label: "Next week",
            until,
        });
    }
    presets
}

/// When a snooze ends, as the shelf and the menu show it: `18:00`,
/// `Tomorrow 9:00`, `Mon 9:00` within a week, else `Nov 3`.
pub(crate) fn wake_label(until: DateTime<Local>, now: DateTime<Local>) -> String {
    let (day, today) = (until.date_naive(), now.date_naive());
    let time = until.format("%-H:%M");
    if day == today {
        time.to_string()
    } else if Some(day) == today.succ_opt() {
        format!("Tomorrow {time}")
    } else if day > today && day < today + ChronoDuration::days(7) {
        format!("{} {time}", until.format("%a"))
    } else {
        until.format("%b %-d").to_string()
    }
}

pub(super) fn local_ms(ms: i64) -> Option<DateTime<Local>> {
    DateTime::<Utc>::from_timestamp_millis(ms).map(|at| at.with_timezone(&Local))
}

/// Pending wake-up: the snooze end it waits for, and the timer.
#[derive(Default)]
pub(super) struct SnoozeWake {
    at_ms: Option<i64>,
    _task: Option<Task<()>>,
}

impl Shell {
    pub(super) fn snooze_chat(
        &mut self,
        chat_id: String,
        until: Option<DateTime<Local>>,
        cx: &mut Context<Self>,
    ) {
        self.close_chat_menu(cx);
        match until {
            Some(until) => self.snooze_chats_until(vec![chat_id], until.timestamp_millis(), cx),
            None => self.mutate(
                serde_json::json!({ "op": "setChatSnooze", "chatId": chat_id, "until": null }),
                cx,
            ),
        }
        cx.notify();
    }

    /// The session menu's Snooze row: opens the presets, or wakes a snoozed
    /// session now.
    pub(super) fn render_snooze_menu_row(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let snoozed = self.chat_is_snoozed(chat_id, cx);
        let id = chat_id.to_owned();
        popover::menu_row(theme, false, format!("chat-menu-snooze-{chat_id}"))
            .id("chat-menu-snooze")
            .debug_selector(|| "chat-menu-snooze".into())
            .on_click(cx.listener(move |this, _, _, cx| {
                if snoozed {
                    this.snooze_chat(id.clone(), None, cx);
                } else if let Some(menu) = this.chat_menu.open_mut() {
                    menu.page = ChatMenuPage::Snooze;
                    cx.notify();
                }
            }))
            .child(
                icon(icons::CLOCK_CIRCLE)
                    .size(px(16.0))
                    .text_color(theme.text_muted),
            )
            .child(div().flex_1().child(SharedString::from(if snoozed {
                "Wake now"
            } else {
                "Snooze"
            })))
            .when(!snoozed, |row| {
                row.child(
                    icon(icons::ALT_ARROW_RIGHT)
                        .size(px(12.0))
                        .text_color(theme.text_faint),
                )
            })
            .into_any_element()
    }

    /// The Snooze page of the session menu: a back row, then the presets
    /// with when each ends. With `bulk` they go to the menu's selection.
    pub(super) fn render_snooze_menu_page(
        &self,
        menu: gpui::Div,
        chat_id: &str,
        bulk: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let now = Local::now();
        let back = popover::menu_row(theme, false, "chat-menu-snooze-back")
            .id("chat-menu-snooze-back")
            .text_color(theme.text_muted)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(menu) = this.chat_menu.open_mut() {
                    menu.page = ChatMenuPage::Root;
                    cx.notify();
                }
            }))
            .child(
                icon(icons::ALT_ARROW_LEFT)
                    .size(px(12.0))
                    .text_color(theme.text_faint),
            )
            .child(SharedString::from("Snooze until"));
        let mut menu = menu.child(back).child(popover::menu_separator());
        for (ix, preset) in snooze_presets(now).into_iter().enumerate() {
            let id = chat_id.to_owned();
            let until = preset.until;
            menu = menu.child(
                popover::menu_row(theme, false, format!("chat-menu-snooze-{ix}-{chat_id}"))
                    .id(("chat-menu-snooze-preset", ix))
                    .debug_selector(move || format!("chat-menu-snooze-{ix}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if bulk {
                            this.snooze_bulk_ids(until.timestamp_millis(), cx);
                        } else {
                            this.snooze_chat(id.clone(), Some(until), cx);
                        }
                    }))
                    .child(div().flex_1().child(SharedString::from(preset.label)))
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text_faint)
                            .child(SharedString::from(wake_label(until, now))),
                    ),
            );
        }
        menu.child(popover::menu_separator())
            .child(self.render_snooze_pick_row(theme, cx))
    }

    /// Whether `chat_id` is snoozed and hidden right now.
    pub(super) fn chat_is_snoozed(&self, chat_id: &str, cx: &App) -> bool {
        let state = self.state.read(cx);
        let now = Utc::now();
        state
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .is_some_and(|chat| {
                halterio_proto::snooze::hides(
                    state.snooze_until_ms(chat_id),
                    state.display_status_for(chat, now),
                    now.timestamp_millis(),
                )
            })
    }

    /// Redraw when the soonest snooze ends, so its session comes back without
    /// waiting for an unrelated update.
    pub(super) fn schedule_snooze_wake(&mut self, cx: &mut Context<Self>) {
        let now_ms = Utc::now().timestamp_millis();
        let next = self
            .state
            .read(cx)
            .sidebar_preferences
            .snoozes
            .iter()
            .map(|snooze| snooze.until_ms)
            .filter(|until| *until > now_ms)
            .min();
        if next == self.snooze_wake.at_ms {
            return;
        }
        self.snooze_wake = SnoozeWake {
            at_ms: next,
            _task: next.map(|at| {
                let wait = std::time::Duration::from_millis((at - now_ms).max(0) as u64 + 50);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    this.update(cx, |this, cx| {
                        this.snooze_wake = SnoozeWake::default();
                        cx.notify();
                    })
                    .ok();
                })
            }),
        };
    }

    /// The Snoozed shelf's chats under the project filter, soonest first.
    pub(super) fn snoozed_sidebar_chats(&self, cx: &App) -> Vec<(i64, halterio_proto::Chat)> {
        let state = self.state.read(cx);
        let in_filter = state.project_filter(self.settings.space_filter.as_deref());
        state
            .snoozed_chats(Utc::now())
            .into_iter()
            .filter(|(_, chat)| in_filter(chat))
            .map(|(until, chat)| (until, chat.clone()))
            .collect()
    }

    /// A woken session sorts as if it had activity when its snooze ended, so
    /// it comes back near the top instead of where it was.
    pub(super) fn sort_woken_snoozes(&self, chat: &mut halterio_proto::Chat, cx: &App) {
        let Some(until) = self.state.read(cx).snooze_until_ms(&chat.id) else {
            return;
        };
        let Some(woke) = DateTime::<Utc>::from_timestamp_millis(until) else {
            return;
        };
        if woke <= Utc::now() && chat.last_message_at.unwrap_or(chat.created_at) < woke {
            chat.last_message_at = Some(woke);
        }
    }

    /// Snoozed sessions, docked above Settled: rows that show when each
    /// comes back. Collapsed by default.
    pub(super) fn render_snoozed_section(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<DockedShelf> {
        // The simpler interface shows snoozed sessions on the Later shelf.
        if self.simple_ui() {
            return None;
        }
        self.schedule_snooze_wake(cx);
        let snoozed = self.snoozed_sidebar_chats(cx);
        if snoozed.is_empty() {
            return None;
        }
        let now = Utc::now();
        let local_now = Local::now();
        let model = self.sidebar_model(cx);
        let rows: Vec<_> = {
            let state = self.state.read(cx);
            snoozed
                .into_iter()
                .map(|(until, chat)| {
                    let corner = local_ms(until)
                        .map(|at| wake_label(at, local_now))
                        .unwrap_or_default()
                        .into();
                    let status = state.display_status_for(&chat, now);
                    let row = self.sidebar_chat_data(status, chat, state, &model);
                    // The corner names when it comes back; only a running session
                    // keeps its status there.
                    let status = if row.status == halterio_proto::ChatIndicator::Working {
                        row.status
                    } else {
                        halterio_proto::ChatIndicator::Idle
                    };
                    ShelfRow {
                        corner,
                        status,
                        jump_label: None,
                        row,
                    }
                })
                .collect()
        };
        let open = self.snoozed_open;
        Some(self.render_sidebar_shelf(
            "snoozed",
            "Snoozed",
            open,
            |shell, open| shell.snoozed_open = open,
            rows,
            theme,
            cx,
        ))
    }
}

impl Shell {
    /// Fixture hook: open the Snoozed shelf and, with `menu_for`, that
    /// session's menu on its Snooze page.
    pub fn fixture_open_snooze(&mut self, menu_for: Option<String>, cx: &mut Context<Self>) {
        self.snoozed_open = true;
        if let Some(chat_id) = menu_for {
            self.chat_menu.open(ChatMenuState {
                chat_id,
                tab: None,
                position: gpui::point(px(120.0), px(260.0)),
                page: ChatMenuPage::Snooze,
                bulk: Vec::new(),
            });
        }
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
    fn presets_follow_the_clock() {
        // Thursday 2026-10-29, 10:30.
        let now = local(2026, 10, 29, 10, 30);
        let presets = snooze_presets(now);
        let labels: Vec<_> = presets.iter().map(|p| p.label).collect();
        assert_eq!(
            labels,
            ["In 1 hour", "This evening", "Tomorrow", "Next week"]
        );
        assert_eq!(presets[1].until, local(2026, 10, 29, 18, 0));
        assert_eq!(presets[2].until, local(2026, 10, 30, 9, 0));
        assert_eq!(presets[3].until, local(2026, 11, 2, 9, 0));

        // After 17:00 there is no "This evening", and on a Sunday "Tomorrow"
        // is already next week.
        let sunday = snooze_presets(local(2026, 11, 1, 20, 0));
        let labels: Vec<_> = sunday.iter().map(|p| p.label).collect();
        assert_eq!(labels, ["In 1 hour", "Tomorrow"]);
        assert_eq!(sunday[1].until, local(2026, 11, 2, 9, 0));
    }

    #[gpui::test]
    fn a_woken_session_comes_back_near_the_top(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir: dir.path().into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: halterio_proto::HarnessId::Mock,
                },
                cx,
            )
        });
        window
            .update(cx, |shell, _, cx| {
                shell.settings.sidebar_organization = SidebarOrganization::InOneList;
                let now = Utc::now();
                shell.state.update(cx, |state, _| {
                    state.workspace_scope = Some(halterio_proto::WorkspaceScope::Development);
                    state.chats = [("woken", 48), ("recent", 1), ("sleeping", 0)]
                        .into_iter()
                        .map(|(id, hours)| {
                            serde_json::from_value(serde_json::json!({
                                "id": id, "deviceId": "local", "archived": false,
                                "createdAt": now - ChronoDuration::hours(hours),
                            }))
                            .unwrap()
                        })
                        .collect();
                    let snooze =
                        |id: &str, until: DateTime<Utc>| halterio_proto::snooze::SidebarSnooze {
                            session_id: id.into(),
                            until_ms: until.timestamp_millis(),
                        };
                    state.sidebar_preferences.snoozes = vec![
                        snooze("woken", now - ChronoDuration::minutes(1)),
                        snooze("sleeping", now + ChronoDuration::hours(1)),
                    ];
                });
                assert_eq!(shell.sidebar_visible_order(cx), ["woken", "recent"]);
                assert!(shell.chat_is_snoozed("sleeping", cx));
                assert!(!shell.chat_is_snoozed("woken", cx));
            })
            .unwrap();
    }

    #[test]
    fn wake_labels_name_the_day_only_when_it_differs() {
        let now = local(2026, 10, 29, 10, 30);
        assert_eq!(wake_label(local(2026, 10, 29, 18, 0), now), "18:00");
        assert_eq!(wake_label(local(2026, 10, 30, 9, 0), now), "Tomorrow 9:00");
        assert_eq!(wake_label(local(2026, 11, 2, 9, 0), now), "Mon 9:00");
        assert_eq!(wake_label(local(2026, 11, 12, 9, 0), now), "Nov 12");
    }
}
