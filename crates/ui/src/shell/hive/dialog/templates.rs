//! "Start from" in the New bug dialog (H7, docs/design/hive.md §4): a
//! template gives a new bug what it is for, lines for its `RULES.md` and
//! `CREW.md`, and at most one timer, which its host proposes paused
//! (`halterio_proto::hive::templates`). Only for a new bug; picking one never
//! touches the name or the face. It fills "What is it for?" while that holds
//! nothing the person typed.

use super::*;
use halterio_proto::hive::templates::{BugTemplate, TEMPLATES, timer_phrase};

/// The "Blank" row's line.
pub(super) const BLANK_DESCRIPTION: &str = "You tell it what it’s for.";

/// The menu's rows are at least this tall: a name and a line under it.
const ROW_HEIGHT: f32 = 46.0;
/// What a row takes on average, a line that wraps counted in: the menu
/// opens over its trigger when this many don't fit under it.
const ROW_ROOM: f32 = 56.0;
/// The menu around its rows: its padding and the air kept from the window.
const MENU_CHROME: f32 = 20.0;

/// What the dialog says under "Start from" once `t` is picked. `tz` is the
/// zone its timer runs in: named when it is UTC, which is also what a
/// computer whose zone can't be read gets (`local_tz`, e.g. on Windows), so
/// the hour said is never taken for local time by mistake.
pub(super) fn template_line(t: &BugTemplate, tz: &str) -> String {
    let mut line = format!(
        "{} It reports first and changes nothing until you say so.",
        t.description
    );
    let zone = if tz == "UTC" { " UTC" } else { "" };
    for timer in t.timers {
        line.push_str(&format!(
            " It proposes a timer, {}{zone}, which waits for your approval and starts paused.",
            timer_phrase(timer)
        ));
    }
    line
}

/// Put `template` on a new bug's `setHiveBug`: its id, and the time zone its
/// timer runs in (this computer's). Nothing without one.
pub(super) fn with_template(
    join: &mut serde_json::Value,
    template: Option<&BugTemplate>,
    tz: &str,
) {
    if let Some(t) = template {
        join["template"] = t.id.into();
        join["templateTz"] = tz.into();
    }
}

/// A new bug's kickoff: the template's when one is picked (it carries the
/// rules, for a host too old to write them), else H6's.
pub(super) fn kickoff_text(
    name: &str,
    purpose: Option<&str>,
    template: Option<&BugTemplate>,
) -> String {
    match template {
        Some(t) => halterio_proto::hive::templates::kickoff_prompt(name, t, purpose),
        None => halterio_proto::hive::kickoff_prompt_for(name, purpose),
    }
}

impl Shell {
    /// Open or close the "Start from" menu. Only one menu is open at once.
    pub(super) fn set_bug_template_menu_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if open
            && self
                .hive
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.menu_open)
        {
            self.set_bug_menu_open(false, cx);
        }
        if let Some(dialog) = self.hive.dialog.as_mut()
            && dialog.template_menu_open != open
        {
            dialog.template_menu_open = open;
            // Closed, the keyboard goes back to the name.
            dialog.focus_pending = !open;
        }
        cx.notify();
    }

    /// A row of the menu: `None` is "Blank". "What is it for?" takes the
    /// template's purpose while it is empty or still the last template's.
    pub(super) fn pick_bug_template(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        let Some(dialog) = self.hive.dialog.as_mut() else {
            return;
        };
        if dialog.mode != Mode::New {
            return;
        }
        let picked = id.and_then(halterio_proto::hive::templates::find);
        let typed =
            halterio_proto::hive::clean_purpose(dialog.purpose.read(cx).text()).unwrap_or_default();
        let ours = typed.is_empty() || dialog.template.is_some_and(|t| t.purpose == typed);
        if ours {
            let text = picked.map_or("", |t| t.purpose).to_owned();
            dialog
                .purpose
                .update(cx, |input, cx| input.set_text(text, cx));
        }
        dialog.template = picked;
        dialog.error = None;
        self.set_bug_template_menu_open(false, cx);
    }

    /// "Start from" and its trigger, then the picked template's line. New
    /// only.
    pub(super) fn render_bug_start_from(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let dialog = self.hive.dialog.as_ref()?;
        if dialog.mode != Mode::New {
            return None;
        }
        let (template, open, busy, trigger) = (
            dialog.template,
            dialog.template_menu_open,
            dialog.creating.is_some(),
            dialog.template_trigger.clone(),
        );
        let measured = trigger.clone();
        let button = div()
            .id("bug-template")
            .debug_selector(|| "bug-template".into())
            .relative()
            .w_full()
            .h(px(36.0))
            .px(px(12.0))
            .gap(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .rounded(px(8.0))
            .border_1()
            .border_color(if open {
                theme.accent
            } else {
                crate::theme::hairline(0.08)
            })
            .bg(crate::theme::ink(0.04))
            .cursor_pointer()
            .child(
                gpui::canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                icon(icons::MAGIC_STICK_3)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(14.0))
                    .text_color(if template.is_some() {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .child(template.map_or("Blank", |t| t.name)),
            )
            .child(
                icon(icons::ALT_ARROW_DOWN)
                    .size(px(12.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .when(!busy, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| {
                    this.set_bug_template_menu_open(!open, cx);
                }))
            });
        let mut block = div()
            .mt(px(16.0))
            .child(div().mb(px(6.0)).child(group_label(theme, "Start from")))
            .child(button);
        if let Some(t) = template {
            block = block.child(
                div()
                    .mt(px(8.0))
                    .debug_selector(|| "bug-template-line".into())
                    .child(popover::dialog_body(
                        theme,
                        template_line(t, &crate::automations::local_tz()),
                    )),
            );
        }
        Some(block)
    }

    /// The "Start from" menu, under its trigger and over the dialog: Blank,
    /// then the templates, each with its line.
    pub(super) fn render_bug_template_menu(
        &mut self,
        theme: &Theme,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.hive.dialog.as_ref()?;
        if !dialog.template_menu_open || dialog.creating.is_some() || dialog.mode != Mode::New {
            return None;
        }
        let (picked, trigger) = (
            dialog.template.map(|t| t.id),
            dialog.template_trigger.clone(),
        );
        let row = |id: Option<&'static str>,
                   name: &'static str,
                   description: &'static str,
                   cx: &mut Context<Self>| {
            let key = format!("bug-template-{}", id.unwrap_or("blank"));
            let selector = key.clone();
            div()
                .id(SharedString::from(key))
                .debug_selector(move || selector.clone())
                .flex_none()
                .min_h(px(ROW_HEIGHT))
                .px(px(8.0))
                .py(px(6.0))
                .gap(px(10.0))
                .flex()
                .flex_row()
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|el| el.bg(crate::theme::ink(0.06)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .truncate()
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(theme.text)
                                .child(name),
                        )
                        .child(
                            // Wraps: the line is what tells them apart.
                            div()
                                .text_size(crate::typography::ui_rems(12.0))
                                .text_color(theme.text_muted)
                                .child(description),
                        ),
                )
                .when(picked == id, |el| {
                    el.child(
                        icon(icons::CHECK)
                            .size(px(13.0))
                            .flex_none()
                            .text_color(theme.accent),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| this.pick_bug_template(id, cx)))
                .into_any_element()
        };
        let mut rows = vec![row(None, "Blank", BLANK_DESCRIPTION, cx)];
        for t in &TEMPLATES {
            rows.push(row(Some(t.id), t.name, t.description, cx));
        }
        let bounds = trigger.get();
        let inside_trigger = trigger.clone();
        // Under its trigger, or over it when there is more room there.
        let height = MENU_CHROME + ROW_ROOM * rows.len() as f32;
        let below = f32::from(viewport.height - bounds.bottom()) - MENU_MARGIN;
        let above = f32::from(bounds.top()) - MENU_MARGIN;
        let upward = below < height && above > below;
        let room = (if upward { above } else { below }).max(ROW_HEIGHT * 2.0);
        let card = popover::popover_card(theme)
            .w(px(f32::from(bounds.size.width).max(MENU_MIN_WIDTH)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.set_bug_template_menu_open(false, cx);
                    cx.stop_propagation();
                }
            }))
            // A press on the trigger is its own toggle.
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if !inside_trigger.get().contains(&event.position) {
                    this.set_bug_template_menu_open(false, cx);
                }
            }))
            .child(
                div()
                    .id("bug-template-list")
                    .max_h(px(room - MENU_CHROME))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows),
            );
        let (position, anchor) = if upward {
            (
                gpui::point(bounds.left(), bounds.top() - px(4.0)),
                gpui::Anchor::BottomLeft,
            )
        } else {
            (
                gpui::point(bounds.left(), bounds.bottom() + px(4.0)),
                gpui::Anchor::TopLeft,
            )
        };
        // Over the dialog, whose own layer is 2.
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(position)
                    .anchor(anchor)
                    .snap_to_window_with_margin(px(8.0))
                    .child(div().occlude().child(card)),
            )
            .priority(3)
            .into_any_element(),
        )
    }

    /// Fixture hook: the New bug dialog with its "Start from" menu open, or
    /// with `pick` picked.
    pub fn fixture_open_bug_templates(&mut self, pick: Option<&str>, cx: &mut Context<Self>) {
        self.open_new_bug(cx);
        match pick {
            Some(id) => self.pick_bug_template(Some(id), cx),
            None => self.set_bug_template_menu_open(true, cx),
        }
    }

    /// Tests: the template the dialog starts from, and whether its menu is
    /// open.
    #[cfg(test)]
    pub(in crate::shell) fn bug_dialog_template(&self) -> Option<(Option<&'static str>, bool)> {
        self.hive
            .dialog
            .as_ref()
            .map(|dialog| (dialog.template.map(|t| t.id), dialog.template_menu_open))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::seed;
    use super::*;
    use crate::shell::panel_interaction_tests::{change, settled, setup};
    use crate::shell::sidebar_selection_tests::{fake_engine, press, runtime};
    use gpui::{TestAppContext, VisualTestContext};
    use halterio_proto::hive::templates::find;
    use serde_json::{Value, json};

    fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear();
        });
        cx.debug_bounds(selector).is_some()
    }

    fn purpose(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
        shell.read_with(cx, |shell, cx| shell.bug_dialog_purpose(cx).unwrap())
    }

    fn template(
        shell: &Entity<Shell>,
        cx: &mut VisualTestContext,
    ) -> Option<(Option<&'static str>, bool)> {
        shell.read_with(cx, |shell, _| shell.bug_dialog_template())
    }

    /// Picked with real clicks: the menu, a template, its line; "What is it
    /// for?" follows the template until the person types their own; the
    /// name and the face stay; Blank takes the template's purpose back.
    #[gpui::test]
    fn starting_from_a_template_fills_what_it_is_for_and_nothing_else(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.open_new_bug(cx);
        });
        settled(&shell, cx);
        let (face, _, _) = shell.read_with(cx, |shell, _| shell.bug_dialog_picks().unwrap());
        assert_eq!(template(&shell, cx), Some((None, false)), "Blank");
        assert!(shown(cx, "bug-template"));
        assert!(!shown(cx, "bug-template-line"));

        press(&shell, cx, "bug-template");
        assert_eq!(template(&shell, cx), Some((None, true)));
        for t in &TEMPLATES {
            let row: &'static str = Box::leak(format!("bug-template-{}", t.id).into_boxed_str());
            assert!(shown(cx, row), "{row}");
        }
        press(&shell, cx, "bug-template-pull-request-review");
        assert_eq!(
            template(&shell, cx),
            Some((Some("pull-request-review"), false))
        );
        assert!(shown(cx, "bug-template-line"));
        assert_eq!(
            purpose(&shell, cx),
            find("pull-request-review").unwrap().purpose
        );
        let (still, picks, _) = shell.read_with(cx, |shell, _| shell.bug_dialog_picks().unwrap());
        assert_eq!(still, face, "a template never picks the face");
        assert!(picks.is_empty(), "nor the projects");

        // Another template replaces its own purpose.
        change(&shell, cx, |shell, _, cx| {
            shell.pick_bug_template(Some("ci-failures"), cx)
        });
        assert_eq!(purpose(&shell, cx), find("ci-failures").unwrap().purpose);
        // Blank takes it back.
        change(&shell, cx, |shell, _, cx| shell.pick_bug_template(None, cx));
        assert_eq!(template(&shell, cx), Some((None, false)));
        assert_eq!(purpose(&shell, cx), "");
        // What the person typed stays, whatever they pick.
        change(&shell, cx, |shell, _, cx| {
            shell.set_bug_dialog_purpose("Review the api", cx);
            shell.pick_bug_template(Some("release-notes"), cx);
        });
        assert_eq!(purpose(&shell, cx), "Review the api");
        change(&shell, cx, |shell, _, cx| shell.pick_bug_template(None, cx));
        assert_eq!(purpose(&shell, cx), "Review the api");
    }

    /// Escape closes the menu first, then the dialog; one menu at a time;
    /// Add to the Hive and Edit don't offer templates.
    #[gpui::test]
    fn only_a_new_bug_starts_from_a_template(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.fixture_open_bug_templates(None, cx);
        });
        settled(&shell, cx);
        assert_eq!(template(&shell, cx), Some((None, true)));
        change(&shell, cx, |shell, _, cx| shell.set_bug_menu_open(true, cx));
        assert_eq!(
            template(&shell, cx),
            Some((None, false)),
            "the projects menu took over"
        );
        assert!(shell.read_with(cx, |shell, _| shell.bug_menu_open()));
        change(&shell, cx, |shell, _, cx| {
            shell.set_bug_template_menu_open(true, cx)
        });
        assert!(!shell.read_with(cx, |shell, _| shell.bug_menu_open()));
        change(&shell, cx, |shell, _, cx| {
            shell.close_hive_overlay(cx);
        });
        assert_eq!(
            template(&shell, cx),
            Some((None, false)),
            "the menu went first"
        );
        change(&shell, cx, |shell, _, cx| {
            shell.close_hive_overlay(cx);
        });
        assert_eq!(template(&shell, cx), None, "then the dialog");

        for adopt in [true, false] {
            change(&shell, cx, |shell, _, cx| {
                if adopt {
                    shell.open_adopt_bug("a".into(), cx);
                } else {
                    shell.open_edit_bug("b".into(), cx);
                }
                shell.pick_bug_template(Some("ci-failures"), cx);
            });
            settled(&shell, cx);
            assert_eq!(template(&shell, cx), Some((None, false)), "adopt: {adopt}");
            assert!(!shown(cx, "bug-template"), "adopt: {adopt}");
            change(&shell, cx, |shell, _, cx| shell.dismiss_bug_dialog(cx));
        }
    }

    /// The bug made from a template says so on its `setHiveBug`, with this
    /// computer's time zone and the template's purpose.
    #[gpui::test]
    fn creating_a_bug_sends_its_template(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell
                .state
                .update(cx, |state, _| state.set_test_engine(engine));
            shell.fixture_open_bug_templates(Some("morning-summary"), cx);
            // A project on this computer: the bug lives here.
            let project = project_rows(shell.state.read(cx)).remove(0);
            assert!(project.note.is_none(), "{:?}", project.name);
            shell.pick_bug_project(project.pick, cx);
            shell.submit_bug_dialog_named("Mornings", cx);
        });
        let mut sent: Vec<Value> = Vec::new();
        for _ in 0..6 {
            cx.run_until_parked();
            let batch: Vec<Value> = std::iter::from_fn(|| requests.try_recv().ok())
                .map(|request| serde_json::from_str::<Value>(&request).unwrap())
                .collect();
            for request in &batch {
                runtime.block_on(async {
                    replies
                        .send(json!({ "id": request["id"], "ok": {} }).to_string())
                        .await
                        .unwrap();
                    // Until the client has read it.
                    while replies.capacity() < replies.max_capacity() {
                        tokio::task::yield_now().await;
                    }
                });
            }
            sent.extend(batch);
        }
        let ops: Vec<&str> = sent
            .iter()
            .filter_map(|request| request["params"]["op"].as_str())
            .collect();
        assert!(
            ops.starts_with(&["createChat", "renameChat", "setHiveBug"]),
            "{ops:?}"
        );
        let join = sent
            .iter()
            .find(|request| request["params"]["op"] == "setHiveBug")
            .unwrap();
        let t = find("morning-summary").unwrap();
        assert_eq!(join["params"]["template"], "morning-summary");
        assert_eq!(join["params"]["templateTz"], crate::automations::local_tz());
        assert_eq!(join["params"]["purpose"], t.purpose);
    }

    #[test]
    fn the_line_says_it_reports_first_and_any_timer_waits() {
        let review = find("pull-request-review").unwrap();
        assert_eq!(
            template_line(review, "Europe/Zurich"),
            "Reviews the pull requests waiting on you and drafts the comments. It reports first \
             and changes nothing until you say so. It proposes a timer, weekdays at 10:00, which \
             waits for your approval and starts paused."
        );
        let notes = find("release-notes").unwrap();
        assert!(
            template_line(notes, "America/Los_Angeles").contains("a timer, on Fri at 15:00, which")
        );
        // UTC is named: it is also what a computer whose zone can't be read gets.
        assert!(template_line(notes, "UTC").contains("a timer, on Fri at 15:00 UTC, which"));
        let fix = find("bug-investigation").unwrap();
        assert!(!template_line(fix, "UTC").contains("timer"));
    }

    #[test]
    fn a_new_bug_names_its_template_only_with_one() {
        let mut join = serde_json::json!({"op": "setHiveBug", "chatId": "c"});
        with_template(&mut join, None, "Europe/Zurich");
        assert!(join.get("template").is_none() && join.get("templateTz").is_none());
        with_template(&mut join, find("ci-failures"), "Europe/Zurich");
        assert_eq!(join["template"], "ci-failures");
        assert_eq!(join["templateTz"], "Europe/Zurich");

        let plain = kickoff_text("Green", Some("Keep it green"), None);
        assert_eq!(
            plain,
            halterio_proto::hive::kickoff_prompt_for("Green", Some("Keep it green"))
        );
        let templated = kickoff_text("Green", Some("Keep it green"), find("ci-failures"));
        assert!(halterio_proto::hive::is_kickoff(&templated));
        assert!(templated.contains("from the “CI failures” template"));
        assert!(templated.contains("You are for this: Keep it green"));
    }
}
