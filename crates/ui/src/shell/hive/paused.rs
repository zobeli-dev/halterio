//! Pausing a bug (docs/design/hive.md §5, H11): "Pause" and "Resume" in a
//! bug's menu, "Pause the Hive" in the section's, "Paused · 3 waiting" on its
//! row, and the Overview's card with its Resume button.
//!
//! The engine on the bug's host holds what would wake it and sends it all as
//! one message on resume (`halterio_engine::hive_pause`); this side only
//! writes the row's `paused` and shows its `held` count.

use super::*;
use crate::settings::widgets;

/// The bug menu's switch: what clicking it does.
pub(super) fn pause_label(paused: bool) -> &'static str {
    if paused { "Resume" } else { "Pause" }
}

/// The section menu's one item: "Pause the Hive" while any listed bug runs.
pub(super) fn pause_hive_label(any_running: bool) -> &'static str {
    if any_running {
        "Pause the Hive"
    } else {
        "Resume the Hive"
    }
}

/// A bug's second line while it is paused (`held` is how many things wait):
/// what needs the person stays, and "Paused · 3 waiting" takes the rest's
/// place.
pub(super) fn with_paused(line: BugLine, held: Option<u32>) -> BugLine {
    match held {
        Some(held) => {
            let paused = halterio_proto::hive::paused_line(held);
            BugLine {
                quiet: Some(match line.quiet.as_deref().and_then(needs_part) {
                    // "Answer its question · 2 more need you · Paused".
                    Some(needs) => format!("{needs} · {paused}").into(),
                    None => paused.into(),
                }),
                attention: line.attention,
            }
        }
        None => line,
    }
}

/// The needs a row's quiet part leads with, when the bug asks a question
/// itself: "2 more need you" (`bug_line_with`), also in front of "· Paused".
pub(super) fn needs_part(quiet: &str) -> Option<&str> {
    let first = quiet.split(" · ").next()?;
    (first.ends_with("need you") || first.ends_with("needs you")).then_some(first)
}

/// A paused bug whose computer is away: "Paused" first (a long away line is
/// cut at its end), then the away line (`away`). Its held count is left
/// out: only the away computer counts it.
pub(super) fn away_and_paused(line: BugLine) -> BugLine {
    BugLine {
        attention: line.attention,
        quiet: Some(match line.quiet {
            Some(quiet) => format!("Paused · {quiet}").into(),
            None => "Paused".into(),
        }),
    }
}

/// Whether the person paused the bug `chat_id`.
pub(super) fn bug_paused(state: &AppState, chat_id: &str) -> bool {
    halterio_proto::hive::bug(&state.sidebar_preferences.hive, chat_id)
        .is_some_and(|bug| bug.paused)
}

/// The op that pauses `chat_id`, or resumes it.
fn op(chat_id: &str, paused: bool) -> serde_json::Value {
    serde_json::json!({ "op": "setHivePaused", "chatId": chat_id, "paused": paused })
}

impl Shell {
    /// Pause or resume one bug.
    pub(super) fn set_bug_paused(&mut self, chat_id: &str, paused: bool, cx: &mut Context<Self>) {
        self.send_hive_switch(op(chat_id, paused), cx);
    }

    /// Whether any bug the Hive lists runs (isn't paused): what the section's
    /// menu offers.
    pub(super) fn hive_any_running(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        hive_listed(state, Utc::now(), self.settings.space_filter.as_deref())
            .iter()
            .any(|id| !bug_paused(state, id))
    }

    /// "Pause the Hive" / "Resume the Hive": every listed bug whose state
    /// differs, one op after another in one task. (`Shell::mutate` keeps one
    /// task, so calling it in a loop would cancel all but the last.)
    pub(super) fn pause_hive(&mut self, paused: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            cx.notify();
            return;
        };
        let state = self.state.read(cx);
        let ids: Vec<String> =
            hive_listed(state, Utc::now(), self.settings.space_filter.as_deref())
                .into_iter()
                .filter(|id| bug_paused(state, id) != paused)
                .collect();
        if ids.is_empty() {
            return;
        }
        let action = if paused {
            "pause the Hive"
        } else {
            "resume the Hive"
        };
        self.hive.pause_task = Some(cx.spawn(async move |this, cx| {
            let mut failed = None;
            for id in ids {
                if let Err(err) = engine.client().call(methods::MUTATE, op(&id, paused)).await {
                    failed.get_or_insert(err);
                }
            }
            if let Some(err) = failed {
                this.update(cx, |shell, cx| {
                    let message = crate::user_error::rpc(action, &err);
                    shell.show_notice(crate::toast::ToastKind::Error, message, cx);
                    cx.notify();
                })
                .ok();
            }
        }));
    }

    /// The Overview's card while the bug is paused: its line, what that
    /// means, and Resume.
    pub(super) fn render_overview_paused(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let bug = halterio_proto::hive::bug(&self.state.read(cx).sidebar_preferences.hive, chat_id)
            .filter(|bug| bug.paused)?;
        let resume_id = chat_id.to_owned();
        Some(
            div()
                .id("hive-overview-paused")
                .debug_selector(|| "hive-overview-paused".into())
                .mt(px(16.0))
                .p(px(12.0))
                .rounded(px(8.0))
                .bg(theme.glass_hover())
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(13.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child(SharedString::from(halterio_proto::hive::paused_line(
                                    bug.held,
                                ))),
                        )
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(12.0))
                                .text_color(theme.text_muted)
                                .child(
                                    "Its crew keep working. What they report, and news about \
their pull requests, waits until you resume it. Its timers skip their runs until then.",
                                ),
                        ),
                )
                .child(
                    widgets::action_button(theme, widgets::ActionTone::Filled)
                        .id("hive-overview-resume")
                        .debug_selector(|| "hive-overview-resume".into())
                        .flex_none()
                        .child("Resume")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_bug_paused(&resume_id, false, cx);
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    /// Fixture hook: the Hive section's own menu, as if its header was
    /// right-clicked.
    pub fn fixture_open_hive_section_menu(&mut self, cx: &mut Context<Self>) {
        self.hive.menu = Some(HiveMenu {
            target: HiveMenuTarget::Section,
            position: gpui::point(px(40.0), px(268.0)),
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{bug_row, seed};
    use super::*;
    use crate::shell::panel_interaction_tests::{change, settled, setup};
    use crate::shell::sidebar_selection_tests::{
        accept_mutates, fake_engine, press, runtime, toasts,
    };
    use gpui::{Modifiers, TestAppContext};

    fn line(attention: Option<&str>, quiet: Option<&str>) -> BugLine {
        BugLine {
            attention: attention.map(|text| text.to_owned().into()),
            quiet: quiet.map(|text| text.to_owned().into()),
        }
    }

    #[test]
    fn a_paused_bug_s_line_keeps_what_needs_the_person() {
        let running = line(None, Some("2 running"));
        assert_eq!(with_paused(running.clone(), None), running);
        assert_eq!(
            with_paused(running, Some(3)),
            line(None, Some("Paused · 3 waiting"))
        );
        assert_eq!(
            with_paused(line(Some("2 need you"), Some("1 running")), Some(0)),
            line(Some("2 need you"), Some("Paused"))
        );
        assert_eq!(
            with_paused(line(Some("Answer its question"), None), Some(0)),
            line(Some("Answer its question"), Some("Paused"))
        );
        // It asks, and its crew wait on the person too: they stay.
        let asks = line(Some("Answer its question"), Some("2 more need you"));
        let paused = with_paused(asks, Some(1));
        assert_eq!(
            paused,
            line(
                Some("Answer its question"),
                Some("2 more need you · Paused · 1 waiting")
            )
        );
        // …and its computer is away as well.
        let away = super::super::away::Away::Offline {
            computer: "Studio".into(),
        };
        let waiting = super::super::away::Waiting {
            message: false,
            reports: 0,
        };
        assert_eq!(
            away_and_paused(super::super::away::away_line(paused, &away, &waiting)),
            line(
                Some("Answer its question"),
                Some("Paused · 2 more need you · Studio is offline")
            )
        );
        // Its computer away: "Paused", then what the away line says.
        assert_eq!(
            away_and_paused(line(None, Some("Studio is offline · 1 report waits"))),
            line(None, Some("Paused · Studio is offline · 1 report waits"))
        );
    }

    #[test]
    fn the_menus_say_what_a_click_does() {
        assert_eq!(pause_label(false), "Pause");
        assert_eq!(pause_label(true), "Resume");
        assert_eq!(pause_hive_label(true), "Pause the Hive");
        assert_eq!(pause_hive_label(false), "Resume the Hive");
        // "Couldn’t pause the bug" / "Couldn’t resume the bug".
        assert_eq!(
            crate::user_error::sidebar_action(&op("b", true)),
            "pause the bug"
        );
        assert_eq!(
            crate::user_error::sidebar_action(&op("b", false)),
            "resume the bug"
        );
    }

    /// Pausing waits for the bug's host (a stopped Cloud computer takes up
    /// to 90 s to start). A sidebar change made meanwhile doesn't drop it,
    /// and when the host refuses, the person is told.
    #[gpui::test]
    fn a_pause_s_failure_shows_after_another_sidebar_change(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.state.update(cx, |state, _| state.set_test_engine(engine));
        });
        settled(&shell, cx);
        change(&shell, cx, |shell, _, cx| {
            shell.set_bug_paused("b", true, cx);
            shell.mutate(serde_json::json!({ "op": "setPinned", "chatId": "a", "pinned": true }), cx);
        });
        cx.run_until_parked();
        let sent: Vec<serde_json::Value> = std::iter::from_fn(|| requests.try_recv().ok())
            .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
            .filter(|request| request["method"] == halterio_rpc::methods::MUTATE)
            .collect();
        let pause = sent
            .iter()
            .find(|request| request["params"]["op"] == "setHivePaused")
            .expect("the pause was sent");
        for request in &sent {
            let reply = if request["id"] == pause["id"] {
                serde_json::json!({ "id": request["id"], "err": "the bug's host is offline" })
            } else {
                serde_json::json!({ "id": request["id"], "ok": { "ok": true } })
            };
            runtime.block_on(async { replies.send(reply.to_string()).await.unwrap() });
        }
        runtime.block_on(async {
            while replies.capacity() < replies.max_capacity() {
                tokio::task::yield_now().await;
            }
        });
        cx.run_until_parked();
        let shown = toasts(cx);
        assert!(
            shown.iter().any(|toast| toast.starts_with("Couldn’t pause the bug")),
            "{shown:?}"
        );
    }

    /// The section's menu pauses every bug it lists, each with its own op,
    /// all of them: one task sends them in turn.
    #[gpui::test]
    fn pause_the_hive_pauses_every_listed_bug(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.state.update(cx, |state, _| {
                state.sidebar_preferences.hive = vec![
                    bug_row("a", Species::Ant, 30),
                    bug_row("b", Species::Bee, 20),
                    bug_row("c", Species::Moth, 10),
                ];
                // Already paused: nothing to send for it.
                state.sidebar_preferences.hive[2].paused = true;
                state.set_test_engine(engine);
            });
        });
        settled(&shell, cx);
        shell.read_with(cx, |shell, cx| assert!(shell.hive_any_running(cx)));
        // A full redraw: a sidebar pane reused from its cache reports no bounds.
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear();
        });
        let header = cx.debug_bounds("hive-toggle").unwrap().center();
        cx.simulate_mouse_down(header, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(header, MouseButton::Right, Modifiers::default());
        settled(&shell, cx);
        press(&shell, cx, "hive-menu-0");
        let ops = accept_mutates(&runtime, &mut requests, &replies, cx);
        let paused: Vec<(&str, bool)> = ops
            .iter()
            .filter(|op| op["op"] == "setHivePaused")
            .map(|op| (op["chatId"].as_str().unwrap(), op["paused"] == true))
            .collect();
        assert_eq!(paused, [("a", true), ("b", true)], "{ops:?}");
        assert_eq!(ops.len(), 2);

        // All paused: the menu resumes them all.
        change(&shell, cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                for bug in &mut state.sidebar_preferences.hive {
                    bug.paused = true;
                }
            });
        });
        shell.read_with(cx, |shell, cx| assert!(!shell.hive_any_running(cx)));
    }
}
