//! What a new bug can start from (H7, H18, docs/design/hive.md §4): the
//! person's own templates, then Halterio's nine, one row each in the New bug
//! dialog. The picked one opens in place: what a bug like it would say, its
//! rules, and its timer. Picking none is "Blank".
//!
//! A template gives a new bug what it is for, lines for its `RULES.md` and
//! `CREW.md`, and at most one timer, which its host proposes paused
//! (`halterio_proto::hive::templates`). Only for a new bug; picking one
//! never touches the face. It fills the purpose while that holds nothing the
//! person typed, and the name until they edit it.

use super::look::focus_ring;
use super::*;
use halterio_proto::hive::own_templates::OwnTemplate;
use halterio_proto::hive::templates::{BugTemplate, TEMPLATES, TemplateTimer, timer_phrase};

/// The picked template shows this many of its rules, then "and 2 more".
const RULES_SHOWN: usize = 2;

/// A template a bug starts from: one of Halterio's, or the person's own.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) enum Start {
    BuiltIn(&'static BugTemplate),
    Own(OwnTemplate),
}

impl Start {
    pub fn id(&self) -> &str {
        match self {
            Start::BuiltIn(t) => t.id,
            Start::Own(t) => &t.id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Start::BuiltIn(t) => t.name,
            Start::Own(t) => &t.name,
        }
    }

    /// What its row says after the name.
    fn description(&self) -> &str {
        match self {
            Start::BuiltIn(t) => t.description,
            Start::Own(t) if t.description.is_empty() => &t.purpose,
            Start::Own(t) => &t.description,
        }
    }

    /// What a bug made from it is for; empty when an own one doesn't say.
    pub fn purpose(&self) -> &str {
        match self {
            Start::BuiltIn(t) => t.purpose,
            Start::Own(t) => &t.purpose,
        }
    }

    /// Its rules, then for the person's own its crew's: all it was saved
    /// with, since a template can hold more than they remember.
    fn rules(&self) -> Vec<&str> {
        match self {
            Start::BuiltIn(t) => t.rules.to_vec(),
            Start::Own(t) => t.rules.iter().chain(&t.crew).map(String::as_str).collect(),
        }
    }

    fn timer(&self) -> Option<&'static TemplateTimer> {
        match self {
            Start::BuiltIn(t) => t.timers.first(),
            Start::Own(_) => None,
        }
    }
}

/// "Proposes a timer, weekdays at 10:00, for you to approve". `tz` is the
/// zone it runs in: named when it is UTC, which is also what a computer
/// whose zone can't be read gets (`local_tz`, e.g. on Windows), so the hour
/// said is never taken for local time by mistake.
pub(super) fn timer_line(timer: &TemplateTimer, tz: &str) -> String {
    let zone = if tz == "UTC" { " UTC" } else { "" };
    format!(
        "Proposes a timer, {}{zone}, for you to approve",
        timer_phrase(timer)
    )
}

/// The rules the picked template shows, and how many more it has. One more
/// is shown instead of counted.
fn shown_rules<'a>(rules: &[&'a str]) -> (Vec<&'a str>, usize) {
    let shown = if rules.len() <= RULES_SHOWN + 1 {
        rules.len()
    } else {
        RULES_SHOWN
    };
    (rules[..shown].to_vec(), rules.len() - shown)
}

/// Put `template` on a new bug's `setHiveBug`: its id, and the time zone its
/// timer runs in (this computer's). Nothing without one.
pub(super) fn with_template(join: &mut serde_json::Value, template: Option<&Start>, tz: &str) {
    if let Some(t) = template {
        join["template"] = t.id().into();
        join["templateTz"] = tz.into();
    }
}

/// A new bug's kickoff: the template's when one is picked (it carries the
/// rules, for a host too old to write them or that never sees the person's
/// own), else H6's.
pub(super) fn kickoff_text(name: &str, purpose: Option<&str>, template: Option<&Start>) -> String {
    use halterio_proto::hive::templates::{kickoff_prompt, own_kickoff_prompt};
    match template {
        Some(Start::BuiltIn(t)) => kickoff_prompt(name, t, purpose),
        Some(Start::Own(t)) => own_kickoff_prompt(name, t, purpose),
        None => halterio_proto::hive::kickoff_prompt_for(name, purpose),
    }
}

/// One child of the list.
enum ListRow {
    Heading(&'static str),
    Template(Start),
}

/// What the list shows, in order: the person's own under "Your templates",
/// then Halterio's (under a heading only when there are both).
fn list_rows(state: &AppState) -> Vec<ListRow> {
    let own = &state.sidebar_preferences.hive_templates;
    let mut rows = Vec::new();
    if !own.is_empty() {
        rows.push(ListRow::Heading("Your templates"));
        rows.extend(
            own.iter()
                .cloned()
                .map(|t| ListRow::Template(Start::Own(t))),
        );
        rows.push(ListRow::Heading("Halterio’s templates"));
    }
    rows.extend(
        TEMPLATES
            .iter()
            .map(|t| ListRow::Template(Start::BuiltIn(t))),
    );
    rows
}

/// Whether the template `id` is still there to start from.
pub(super) fn offered(state: &AppState, id: &str) -> bool {
    starts(state).iter().any(|start| start.id() == id)
}

/// The templates in the order the arrows walk them.
fn starts(state: &AppState) -> Vec<Start> {
    list_rows(state)
        .into_iter()
        .filter_map(|row| match row {
            ListRow::Template(start) => Some(start),
            ListRow::Heading(_) => None,
        })
        .collect()
}

impl Shell {
    /// Pick a template, or `None` for "Blank". The purpose takes the
    /// template's while it is empty or still the last template's; the name
    /// follows until the person edits it.
    pub(super) fn pick_bug_template(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        let options = list_rows(self.state.read(cx));
        let at = id.and_then(|id| {
            options
                .iter()
                .position(|row| matches!(row, ListRow::Template(start) if start.id() == id))
        });
        let Some(dialog) = self.hive.dialog.as_mut() else {
            return;
        };
        if dialog.mode != Mode::New {
            return;
        }
        let picked = at.and_then(|ix| match &options[ix] {
            ListRow::Template(start) => Some(start.clone()),
            ListRow::Heading(_) => None,
        });
        let typed =
            halterio_proto::hive::clean_purpose(dialog.purpose.read(cx).text()).unwrap_or_default();
        let ours = typed.is_empty()
            || dialog
                .template
                .as_ref()
                .is_some_and(|t| t.purpose() == typed);
        let fill = picked.as_ref().map_or("", Start::purpose).to_owned();
        dialog.template = picked;
        dialog.error = None;
        dialog.reveal = at;
        if ours {
            dialog
                .purpose
                .update(cx, |input, cx| input.set_text(fill, cx));
        }
        self.follow_bug_name(cx);
        cx.notify();
    }

    /// An arrow in the list: the next template, or the one before. Up from
    /// the first picks none.
    fn step_bug_template(&mut self, back: bool, cx: &mut Context<Self>) {
        let options = starts(self.state.read(cx));
        let Some(dialog) = self.hive.dialog.as_ref() else {
            return;
        };
        if dialog.creating.is_some() {
            return;
        }
        let at = dialog
            .template
            .as_ref()
            .and_then(|picked| options.iter().position(|start| start.id() == picked.id()));
        let next = match (at, back) {
            (None, true) | (Some(0), true) => None,
            (None, false) => Some(0),
            (Some(ix), true) => Some(ix - 1),
            (Some(ix), false) => Some((ix + 1).min(options.len() - 1)),
        };
        let id = next
            .and_then(|ix| options.get(ix))
            .map(|start| start.id().to_owned());
        self.pick_bug_template(id.as_deref(), cx);
    }

    /// Remove one of the person's templates, with an Undo that saves it
    /// again. Bugs made from it stay as they are.
    pub(super) fn remove_own_template(&mut self, template: OwnTemplate, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.fail_bug_dialog(message.to_string(), cx);
            return;
        };
        let params = serde_json::json!({ "op": "removeHiveTemplate", "id": template.id });
        cx.spawn(async move |this, cx| {
            let removed = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |shell, cx| {
                if let Err(error) = removed {
                    let message = crate::user_error::rpc("remove the template", &error);
                    shell.show_notice(crate::toast::ToastKind::Error, message, cx);
                    cx.notify();
                    return;
                }
                let picked = shell
                    .hive
                    .dialog
                    .as_ref()
                    .and_then(|dialog| dialog.template.as_ref())
                    .is_some_and(|start| start.id() == template.id);
                if picked {
                    shell.pick_bug_template(None, cx);
                }
                // Until the preferences watch says the same.
                shell.state.update(cx, |state, cx| {
                    state
                        .sidebar_preferences
                        .hive_templates
                        .retain(|kept| kept.id != template.id);
                    cx.notify();
                });
                let view = cx.entity().downgrade();
                let message = format!("Removed the template “{}”", template.name);
                crate::toast::show_undo(
                    cx,
                    crate::toast::ToastKind::Info,
                    message,
                    move |_, cx| {
                        let save = super::super::save_template::save_params(&template);
                        view.update(cx, |shell, cx| shell.send_hive_switch(save, cx))
                            .ok();
                    },
                );
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The templates, a scrolling list and one tab stop: the arrows move the
    /// pick, Enter creates the bug.
    pub(super) fn render_bug_templates(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = list_rows(self.state.read(cx));
        let Some(dialog) = self.hive.dialog.as_ref() else {
            return div().into_any_element();
        };
        let (picked, busy, scroll, focus) = (
            dialog.template.clone(),
            dialog.creating.is_some(),
            dialog.list_scroll.clone(),
            dialog.list_focus.clone(),
        );
        let children: Vec<AnyElement> = rows
            .into_iter()
            .map(|row| match row {
                ListRow::Heading(label) => div()
                    .flex_none()
                    .px(px(8.0))
                    .pt(px(8.0))
                    .pb(px(4.0))
                    .child(group_label(theme, label))
                    .into_any_element(),
                ListRow::Template(start) => {
                    let on = picked.as_ref().is_some_and(|t| t.id() == start.id());
                    self.render_bug_template_row(start, on, busy, theme, cx)
                }
            })
            .collect();
        let handle = focus.clone();
        let list = popover::menu_scroll_list("bug-template-list", &scroll)
            .size_full()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(children);
        let host = div()
            .id("bug-templates")
            .debug_selector(|| "bug-templates".into())
            .track_focus(&focus)
            .role(gpui::Role::RadioGroup)
            .aria_label("Start from a template")
            .rounded(px(8.0));
        focus_ring(host, theme, false)
            .flex_1()
            .min_h_0()
            .mx(px(-popover::CARD_INSET))
            .on_key_down(
                cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    // A button inside the opened row has its own keys.
                    if !handle.is_focused(window) {
                        return;
                    }
                    match event.keystroke.key.as_str() {
                        "up" => this.step_bug_template(true, cx),
                        "down" => this.step_bug_template(false, cx),
                        "enter" => this.submit_bug_dialog(cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }),
            )
            .child(popover::faded_menu_list(&scroll, list))
            .into_any_element()
    }

    /// One template: its name, then what it does; picked, what a bug like it
    /// would say and what comes with it. A click on the picked one lets it go.
    fn render_bug_template_row(
        &self,
        start: Start,
        on: bool,
        busy: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = start.id().to_owned();
        let selector = format!("bug-template-{id}");
        let (name, description) = (start.name().to_owned(), start.description().to_owned());
        let label = if description.is_empty() {
            name.clone()
        } else {
            format!("{name}. {description}")
        };
        let text = format!("{name}  {description}");
        let line = gpui::StyledText::new(text).with_highlights([(
            0..name.len(),
            gpui::HighlightStyle {
                color: Some(theme.text),
                font_weight: Some(gpui::FontWeight::MEDIUM),
                ..Default::default()
            },
        )]);
        let clicked = (!on).then(|| id.clone());
        let head = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(gpui::Role::RadioButton)
            .aria_label(label)
            .aria_toggled(on.into())
            .when(on, |el| el.aria_active_descendant())
            .px(px(8.0))
            .py(px(6.0))
            .gap(px(8.0))
            .flex()
            .flex_row()
            .items_start()
            .rounded(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(crate::typography::ui_rems(13.0))
                    .line_height(px(18.0))
                    .text_color(theme.text_muted)
                    .child(line),
            )
            .when(on, |el| {
                el.child(
                    icon(icons::CHECK)
                        .mt(px(3.0))
                        .size(px(13.0))
                        .flex_none()
                        .text_color(theme.accent),
                )
            })
            .when(!busy, |el| {
                el.cursor_pointer()
                    .when(!on, |el| el.hover(|el| el.bg(crate::theme::ink(0.06))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick_bug_template(clicked.as_deref(), cx)
                    }))
            });
        div()
            .flex_none()
            .rounded(px(8.0))
            .when(on, |el| el.bg(theme.accent.opacity(0.12)))
            .child(head)
            .when(on, |el| {
                el.child(self.render_bug_template_details(&start, busy, theme, cx))
            })
            .into_any_element()
    }

    fn render_bug_template_details(
        &self,
        start: &Start,
        busy: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let quiet = |text: SharedString| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(px(17.0))
                .text_color(theme.text_muted)
                .child(text)
        };
        let mut details = div()
            .debug_selector(|| "bug-template-details".into())
            .px(px(8.0))
            .pb(px(8.0))
            .flex()
            .flex_col()
            .gap(px(8.0));
        if let Start::BuiltIn(t) = start {
            details = details.child(
                div()
                    .debug_selector(|| "bug-template-example".into())
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(quiet("It would tell you things like".into()))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .line_height(px(18.0))
                            .text_color(theme.text)
                            .child(t.example),
                    ),
            );
        }
        let rules = start.rules();
        let (shown, more) = shown_rules(&rules);
        if !shown.is_empty() {
            details = details.child(
                div()
                    .debug_selector(|| "bug-template-rules".into())
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(quiet("Its rules".into()))
                    .children(shown.into_iter().map(|rule| {
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .text_size(crate::typography::ui_rems(12.0))
                            .line_height(px(17.0))
                            .text_color(theme.text)
                            .child(div().flex_none().text_color(theme.text_muted).child("•"))
                            .child(div().flex_1().min_w_0().child(rule.to_owned()))
                    }))
                    .when(more > 0, |el| {
                        el.child(quiet(format!("and {more} more").into()))
                    }),
            );
        }
        if let Some(timer) = start.timer() {
            details = details.child(
                quiet(timer_line(timer, &crate::automations::local_tz()).into())
                    .debug_selector(|| "bug-template-timer".into()),
            );
        }
        if let (Start::Own(own), false) = (start, busy) {
            let own = own.clone();
            let label = format!("Remove the template {}", own.name);
            details = details.child(
                div().flex().flex_row().child(
                    crate::settings::widgets::text_action(
                        theme,
                        crate::settings::widgets::ActionTone::QuietDanger,
                        "Remove template",
                    )
                    .ml(px(-10.0))
                    .id("bug-template-remove")
                    .debug_selector(|| "bug-template-remove".into())
                    .aria_label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.remove_own_template(own.clone(), cx);
                    })),
                ),
            );
        }
        details
    }

    /// Fixture hook: the New bug dialog, with `pick` picked.
    pub fn fixture_open_bug_templates(&mut self, pick: Option<&str>, cx: &mut Context<Self>) {
        self.open_new_bug(cx);
        if pick.is_some() {
            self.pick_bug_template(pick, cx);
        }
    }

    /// Tests: the id of the template the dialog starts from.
    #[cfg(test)]
    pub(in crate::shell) fn bug_dialog_template(&self) -> Option<Option<String>> {
        self.hive
            .dialog
            .as_ref()
            .map(|dialog| dialog.template.as_ref().map(|t| t.id().to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::seed;
    use super::*;
    use crate::shell::panel_interaction_tests::{change, settled, setup};
    use crate::shell::sidebar_selection_tests::{
        accept_mutates, fake_engine, press, runtime, toasts,
    };
    use gpui::{TestAppContext, VisualTestContext};
    use halterio_proto::capabilities::HIVE_OUTCOMES_V1;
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

    fn name(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
        shell.read_with(cx, |shell, cx| shell.bug_dialog_name_new(cx).unwrap().0)
    }

    /// The dialog's template: outer `None` without a dialog, inner for Blank.
    fn template(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<Option<String>> {
        shell.read_with(cx, |shell, _| shell.bug_dialog_template())
    }

    fn picked(id: &str) -> Option<Option<String>> {
        Some(Some(id.to_owned()))
    }

    fn own() -> OwnTemplate {
        serde_json::from_value(json!({
            "id": "my-1", "name": "Shop keeper", "description": "Keeps the shop green",
            "purpose": "Keep the shop’s checkout green",
            "rules": ["Never push.", "Ask first."], "crew": ["Run the tests.", "Be brief."],
            "createdAt": Utc::now(),
        }))
        .unwrap()
    }

    fn with_own(shell: &mut Shell, cx: &mut Context<Shell>) {
        shell.state.update(cx, |state, _| {
            state.sidebar_preferences.hive_templates = vec![own()];
        });
    }

    /// Picked with real clicks: the row opens in place; "What should it take
    /// care of?" follows the template until the person types their own; the
    /// face and the projects stay; letting it go takes its purpose back.
    #[gpui::test]
    fn starting_from_a_template_fills_what_it_is_for_and_its_name(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.open_new_bug(cx);
        });
        settled(&shell, cx);
        let (face, _, _) = shell.read_with(cx, |shell, _| shell.bug_dialog_picks().unwrap());
        assert_eq!(template(&shell, cx), Some(None), "Blank");
        for t in &TEMPLATES {
            let row: &'static str = Box::leak(format!("bug-template-{}", t.id).into_boxed_str());
            assert!(shown(cx, row), "{row}: the list is in view at once");
        }
        assert!(!shown(cx, "bug-template-details"));

        press(&shell, cx, "bug-template-pull-request-review");
        assert_eq!(template(&shell, cx), picked("pull-request-review"));
        for part in [
            "bug-template-example",
            "bug-template-rules",
            "bug-template-timer",
        ] {
            assert!(shown(cx, part), "{part}");
        }
        let review = find("pull-request-review").unwrap();
        assert_eq!(purpose(&shell, cx), review.purpose);
        assert_eq!(name(&shell, cx), review.name);
        let (still, picks, _) = shell.read_with(cx, |shell, _| shell.bug_dialog_picks().unwrap());
        assert_eq!(still, face, "a template never picks the face");
        assert!(picks.is_empty(), "nor the projects");

        // Another template replaces what the last one filled in.
        change(&shell, cx, |shell, _, cx| {
            shell.pick_bug_template(Some("ci-failures"), cx)
        });
        settled(&shell, cx);
        assert_eq!(purpose(&shell, cx), find("ci-failures").unwrap().purpose);
        assert_eq!(name(&shell, cx), find("ci-failures").unwrap().name);
        // A click on the picked one lets it go.
        press(&shell, cx, "bug-template-ci-failures");
        assert_eq!(template(&shell, cx), Some(None));
        assert_eq!(purpose(&shell, cx), "");
        assert_eq!(name(&shell, cx), "");
        // What the person typed stays, whatever they pick.
        change(&shell, cx, |shell, _, cx| {
            shell.set_bug_dialog_purpose("Review the api", cx);
            shell.pick_bug_template(Some("release-notes"), cx);
        });
        assert_eq!(purpose(&shell, cx), "Review the api");
        change(&shell, cx, |shell, _, cx| shell.pick_bug_template(None, cx));
        assert_eq!(purpose(&shell, cx), "Review the api");
    }

    /// The name follows the job until the person gives it one, and then no
    /// template and no word typed changes it.
    #[gpui::test]
    fn the_name_follows_the_job_until_it_is_edited(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.open_new_bug(cx);
            shell.set_bug_dialog_purpose("keep the checkout green, always", cx);
        });
        settled(&shell, cx);
        assert_eq!(name(&shell, cx), "Keep the checkout green");
        change(&shell, cx, |shell, _, cx| {
            shell.pick_bug_template(Some("ci-failures"), cx)
        });
        settled(&shell, cx);
        assert_eq!(name(&shell, cx), "CI failures", "picked: the template's");
        change(&shell, cx, |shell, _, cx| {
            let input = shell.hive.dialog.as_ref().unwrap().input.clone();
            input.update(cx, |input, cx| input.set_text("Greta", cx));
        });
        settled(&shell, cx);
        change(&shell, cx, |shell, _, cx| {
            shell.pick_bug_template(Some("release-notes"), cx);
            shell.set_bug_dialog_purpose("Something else", cx);
        });
        settled(&shell, cx);
        assert_eq!(name(&shell, cx), "Greta");
    }

    /// Escape closes the projects menu first, then the dialog; Add to the
    /// Hive and Edit don't offer templates.
    #[gpui::test]
    fn only_a_new_bug_starts_from_a_template(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.open_new_bug(cx);
            shell.set_bug_menu_open(true, cx);
        });
        settled(&shell, cx);
        change(&shell, cx, |shell, _, cx| {
            shell.close_hive_overlay(cx);
        });
        assert!(!shell.read_with(cx, |shell, _| shell.bug_menu_open()));
        assert_eq!(template(&shell, cx), Some(None), "the menu went first");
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
            assert_eq!(template(&shell, cx), Some(None), "adopt: {adopt}");
            assert!(!shown(cx, "bug-templates"), "adopt: {adopt}");
            assert!(shown(cx, "bug-hues"), "adopt: {adopt}");
            change(&shell, cx, |shell, _, cx| shell.dismiss_bug_dialog(cx));
        }
    }

    /// The whole of New bug from the keyboard: it opens on the job, Tab goes
    /// round inside the dialog, the arrows move the pick and Up from the
    /// first lets it go.
    #[gpui::test]
    fn the_list_is_one_stop_and_the_arrows_move_the_pick(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.open_new_bug(cx);
        });
        settled(&shell, cx);
        shown(cx, "bug-templates");
        cx.simulate_input("Watch CI");
        settled(&shell, cx);
        assert_eq!(
            purpose(&shell, cx),
            "Watch CI",
            "the keyboard is on the job"
        );
        assert_eq!(name(&shell, cx), "Watch CI");
        cx.simulate_keystrokes("tab");
        let on_list = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let dialog = shell.read(cx).hive.dialog.as_ref().unwrap();
                dialog.list_focus.is_focused(window)
            })
        };
        assert!(on_list(&shell, cx));
        cx.simulate_keystrokes("down");
        assert_eq!(template(&shell, cx), picked(TEMPLATES[0].id));
        cx.simulate_keystrokes("down");
        assert_eq!(template(&shell, cx), picked(TEMPLATES[1].id));
        cx.simulate_keystrokes("up up");
        assert_eq!(template(&shell, cx), Some(None));
        assert_eq!(purpose(&shell, cx), "Watch CI");
        // Round every stop and back, never out of the dialog.
        let mut stops = 0;
        loop {
            cx.simulate_keystrokes("tab");
            settled(&shell, cx);
            stops += 1;
            let inside = cx.update(|window, cx| {
                let root = shell
                    .read(cx)
                    .hive
                    .dialog
                    .as_ref()
                    .unwrap()
                    .root_focus
                    .clone();
                root.contains_focused(window, cx)
            });
            assert!(inside, "stop {stops}");
            if on_list(&shell, cx) {
                break;
            }
            assert!(stops < 20, "Tab never came back to the list");
        }
        assert_eq!(
            stops, 9,
            "where it works, Cancel, Create, name, colors, faces, ✕, the job, the list"
        );
    }

    /// Closed with the ✕ or Escape, New bug comes back as it was; Cancel
    /// starts over, and an untouched one leaves nothing.
    #[gpui::test]
    fn a_new_bug_closed_unmade_comes_back_as_it_was(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.open_new_bug(cx);
            shell.pick_bug_template(Some("ci-failures"), cx);
            shell.set_bug_dialog_purpose("Watch the api’s CI", cx);
            shell.set_bug_hue(Some(228), cx);
        });
        settled(&shell, cx);
        press(&shell, cx, "bug-dialog-close");
        assert_eq!(template(&shell, cx), None);
        // Another dialog in between doesn't touch it.
        change(&shell, cx, |shell, _, cx| {
            shell.open_edit_bug("b".into(), cx);
            shell.close_hive_overlay(cx);
            shell.open_new_bug(cx);
        });
        settled(&shell, cx);
        assert_eq!(template(&shell, cx), picked("ci-failures"));
        assert_eq!(purpose(&shell, cx), "Watch the api’s CI");
        let hue = shell.read_with(cx, |shell, _| shell.hive.dialog.as_ref().unwrap().hue);
        assert_eq!(hue, Some(228));
        press(&shell, cx, "bug-dialog-cancel");
        change(&shell, cx, |shell, _, cx| shell.open_new_bug(cx));
        settled(&shell, cx);
        assert_eq!(template(&shell, cx), Some(None));
        assert_eq!(purpose(&shell, cx), "");
        change(&shell, cx, |shell, _, cx| {
            shell.close_hive_overlay(cx);
            assert!(shell.hive.new_draft.is_none());
        });
    }

    fn create_from(
        id: &'static str,
        prepare: impl FnOnce(&mut Shell, &mut Context<Shell>) + 'static,
        cx: &mut TestAppContext,
    ) -> Vec<Value> {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let engine = engine.with_test_capability(HIVE_OUTCOMES_V1);
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            with_own(shell, cx);
            shell
                .state
                .update(cx, |state, _| state.set_test_engine(engine));
            shell.fixture_open_bug_templates(Some(id), cx);
            prepare(shell, cx);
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
        sent
    }

    fn join(sent: &[Value]) -> &Value {
        &sent
            .iter()
            .find(|request| request["params"]["op"] == "setHiveBug")
            .unwrap()["params"]
    }

    /// The bug made from a template says so on its `setHiveBug`, with this
    /// computer's time zone and the template's purpose; no colour picked,
    /// none sent.
    #[gpui::test]
    fn creating_a_bug_sends_its_template(cx: &mut TestAppContext) {
        let sent = create_from("morning-summary", |_, _| {}, cx);
        let join = join(&sent);
        let t = find("morning-summary").unwrap();
        assert_eq!(join["template"], "morning-summary");
        assert_eq!(join["templateTz"], crate::automations::local_tz());
        assert_eq!(join["purpose"], t.purpose);
        assert!(join.get("hue").is_none(), "{join}");
    }

    /// One of the person's own is sent the same way, and so is a colour.
    #[gpui::test]
    fn creating_a_bug_sends_an_own_template_and_the_colour(cx: &mut TestAppContext) {
        let sent = create_from("my-1", |shell, cx| shell.set_bug_hue(Some(228), cx), cx);
        let join = join(&sent);
        assert_eq!(join["template"], "my-1");
        assert_eq!(join["purpose"], own().purpose);
        assert_eq!(join["hue"], 228);
    }

    /// "Your templates" come first, are used like any other, and one is
    /// removed from here, with an Undo that saves the same one again.
    #[gpui::test]
    fn an_own_template_is_removed_from_the_list_and_undone(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let engine = engine.with_test_capability(HIVE_OUTCOMES_V1);
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            with_own(shell, cx);
            shell
                .state
                .update(cx, |state, _| state.set_test_engine(engine));
            assert_eq!(
                starts(shell.state.read(cx))[0],
                Start::Own(own_of(shell, cx))
            );
            shell.open_new_bug(cx);
        });
        settled(&shell, cx);
        press(&shell, cx, "bug-template-my-1");
        assert_eq!(purpose(&shell, cx), own().purpose);
        assert_eq!(name(&shell, cx), "Shop keeper");
        assert!(!shown(cx, "bug-template-example"), "it says none");
        press(&shell, cx, "bug-template-remove");
        let sent = accept_mutates(&runtime, &mut requests, &replies, cx);
        assert_eq!(sent, [json!({"op": "removeHiveTemplate", "id": "my-1"})]);
        settled(&shell, cx);
        assert_eq!(template(&shell, cx), Some(None));
        assert_eq!(purpose(&shell, cx), "");
        assert!(!shown(cx, "bug-template-my-1"));
        assert!(
            toasts(cx).iter().any(|text| text.contains("Shop keeper")),
            "{:?}",
            toasts(cx)
        );
        cx.update(|window, cx| {
            let (label, undo) = crate::toast::last_action(cx).unwrap();
            assert_eq!(label, "Undo");
            undo(window, cx);
        });
        let sent = accept_mutates(&runtime, &mut requests, &replies, cx);
        let t = own();
        assert_eq!(
            sent,
            [json!({
                "op": "saveHiveTemplate", "id": t.id, "name": t.name,
                "description": t.description, "purpose": t.purpose,
                "rules": t.rules, "crew": t.crew,
            })]
        );
    }

    /// The colour on Edit: shown as it is, sent only when it changed, and
    /// the first swatch takes it off again.
    #[gpui::test]
    fn an_edit_sends_the_colour_only_when_it_changed(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let engine = engine.with_test_capability(HIVE_OUTCOMES_V1);
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.state.update(cx, |state, _| {
                state.set_test_engine(engine);
                state.sidebar_preferences.hive[0].hue = Some(228);
            });
        });
        for (pick, sent_hue) in [
            (None, None),
            (Some("bug-hue-228"), None),
            (Some("bug-hue-262"), Some(262)),
            (Some("bug-hue-own"), Some(-1)),
        ] {
            change(&shell, cx, |shell, _, cx| {
                shell.open_edit_bug("b".into(), cx);
            });
            settled(&shell, cx);
            assert_eq!(
                shell.read_with(cx, |shell, _| shell.hive.dialog.as_ref().unwrap().hue),
                Some(228)
            );
            if let Some(pick) = pick {
                press(&shell, cx, pick);
            }
            press(&shell, cx, "bug-dialog-confirm");
            let sent = accept_mutates(&runtime, &mut requests, &replies, cx);
            assert_eq!(sent.len(), 1, "{sent:?}");
            assert_eq!(sent[0]["op"], "setHiveBug");
            assert_eq!(
                sent[0].get("hue").and_then(Value::as_i64),
                sent_hue,
                "{pick:?}"
            );
            settled(&shell, cx);
        }
    }

    /// An engine too old for a colour isn't offered one.
    #[gpui::test]
    fn an_older_engine_shows_no_colours(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, _requests, _replies) = fake_engine();
        let engine = engine.with_test_engine_info(|info| {
            info.capabilities
                .retain(|capability| capability != HIVE_OUTCOMES_V1)
        });
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell
                .state
                .update(cx, |state, _| state.set_test_engine(engine));
            shell.open_edit_bug("b".into(), cx);
        });
        settled(&shell, cx);
        assert!(shown(cx, "bug-faces"));
        assert!(!shown(cx, "bug-hues"));
    }

    /// The projects menu without a mouse: Enter on its trigger, the arrows
    /// and Enter in it, and the keyboard back on the trigger.
    #[gpui::test]
    fn the_projects_menu_works_from_the_keyboard(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.open_new_bug(cx);
        });
        settled(&shell, cx);
        // A button clicks as the key comes up.
        let enter = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
            cx.simulate_keystrokes("enter");
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").unwrap(),
            });
            settled(shell, cx);
        };
        shown(cx, "bug-projects");
        cx.simulate_keystrokes("tab tab");
        settled(&shell, cx);
        enter(&shell, cx);
        settled(&shell, cx);
        assert!(shell.read_with(cx, |shell, _| shell.bug_menu_open()));
        shown(cx, "bug-pick-list");
        cx.simulate_keystrokes("down down");
        enter(&shell, cx);
        let picks = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
            shell.read_with(cx, |shell, _| shell.bug_dialog_picks().unwrap().1)
        };
        assert_eq!(picks(&shell, cx), [Pick::Project("infra".into())]);
        assert!(!shell.read_with(cx, |shell, _| shell.bug_menu_open()));
        shown(cx, "bug-projects");
        // Back on the trigger: Enter opens it again. Typed, Enter takes the
        // best match.
        enter(&shell, cx);
        shown(cx, "bug-pick-list");
        cx.simulate_input("we");
        settled(&shell, cx);
        enter(&shell, cx);
        assert_eq!(picks(&shell, cx), [Pick::Project("web".into())]);
        // Escape closes the menu alone.
        shown(cx, "bug-projects");
        enter(&shell, cx);
        shown(cx, "bug-pick-list");
        cx.simulate_keystrokes("escape");
        settled(&shell, cx);
        assert!(!shell.read_with(cx, |shell, _| shell.bug_menu_open()));
        assert_eq!(template(&shell, cx), Some(None), "the dialog stays");
    }

    /// The smallest window: everything needed to make or save a bug is in
    /// it, with a template open, a long job and an error to show.
    #[gpui::test]
    fn the_smallest_window_keeps_create_in_reach(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = setup(cx);
        let small = gpui::size(px(640.0), px(480.0));
        cx.simulate_resize(small);
        for edit in [false, true] {
            change(&shell, cx, |shell, _, cx| {
                seed(shell, cx);
                if edit {
                    shell.open_edit_bug("b".into(), cx);
                } else {
                    shell.open_new_bug(cx);
                    shell.pick_bug_template(Some("pull-request-review"), cx);
                }
                shell.set_bug_dialog_purpose(&"Watch the checkout and ".repeat(9), cx);
                shell.fail_bug_dialog("Couldn’t create the bug. ".repeat(12), cx);
            });
            settled(&shell, cx);
            settled(&shell, cx);
            assert!(shown(cx, "bug-dialog-confirm"));
            let window = gpui::Bounds::new(gpui::Point::default(), small);
            for part in [
                "bug-dialog-card",
                "bug-dialog-confirm",
                "bug-dialog-cancel",
                "bug-dialog-close",
            ] {
                let at = cx.debug_bounds(part).unwrap();
                assert!(
                    window.contains(&at.origin) && window.contains(&at.bottom_right()),
                    "{part} is outside, edit {edit}: {at:?}"
                );
            }
            if !edit {
                let list = cx.debug_bounds("bug-templates").unwrap();
                assert!(list.size.height >= px(70.0), "{list:?}");
                let at = cx.debug_bounds("bug-projects").unwrap();
                assert!(
                    at.top() >= list.bottom(),
                    "nothing overlaps: {at:?} {list:?}"
                );
            }
            change(&shell, cx, |shell, _, cx| shell.cancel_bug_dialog(cx));
        }
    }

    fn own_of(shell: &Shell, cx: &App) -> OwnTemplate {
        shell.state.read(cx).sidebar_preferences.hive_templates[0].clone()
    }

    #[test]
    fn a_picked_template_says_its_timer_waits_and_counts_its_rules() {
        let timer = |id: &str| Start::BuiltIn(find(id).unwrap()).timer();
        assert_eq!(
            timer_line(timer("pull-request-review").unwrap(), "Europe/Zurich"),
            "Proposes a timer, weekdays at 10:00, for you to approve"
        );
        // UTC is named: it is also what a computer whose zone can't be read gets.
        assert_eq!(
            timer_line(timer("release-notes").unwrap(), "UTC"),
            "Proposes a timer, on Fri at 15:00 UTC, for you to approve"
        );
        assert!(timer("bug-investigation").is_none());
        assert!(Start::Own(own()).timer().is_none());

        assert_eq!(shown_rules(&["a", "b", "c"]), (vec!["a", "b", "c"], 0));
        assert_eq!(shown_rules(&["a", "b", "c", "d"]), (vec!["a", "b"], 2));
        assert_eq!(shown_rules(&[]), (vec![], 0));
        assert_eq!(
            Start::Own(own()).rules(),
            ["Never push.", "Ask first.", "Run the tests.", "Be brief."]
        );
    }

    #[test]
    fn a_new_bug_names_its_template_only_with_one() {
        let mut join = serde_json::json!({"op": "setHiveBug", "chatId": "c"});
        with_template(&mut join, None, "Europe/Zurich");
        assert!(join.get("template").is_none() && join.get("templateTz").is_none());
        let ci = Start::BuiltIn(find("ci-failures").unwrap());
        with_template(&mut join, Some(&ci), "Europe/Zurich");
        assert_eq!(join["template"], "ci-failures");
        assert_eq!(join["templateTz"], "Europe/Zurich");

        let plain = kickoff_text("Green", Some("Keep it green"), None);
        assert_eq!(
            plain,
            halterio_proto::hive::kickoff_prompt_for("Green", Some("Keep it green"))
        );
        let templated = kickoff_text("Green", Some("Keep it green"), Some(&ci));
        assert!(halterio_proto::hive::is_kickoff(&templated));
        assert!(templated.contains("from the “CI failures” template"));
        assert!(templated.contains("You are for this: Keep it green"));
        let mine = kickoff_text("Till", None, Some(&Start::Own(own())));
        assert!(halterio_proto::hive::is_kickoff(&mine));
        assert!(mine.contains("- Never push."), "it carries the rules");
    }
}
