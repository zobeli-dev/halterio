//! "Save as template…" in a bug's menu (H18, docs/design/hive.md §4): the bug
//! as something new bugs can start from. Its rules are read from its own
//! computer (`HiveFiles`: `RULES.md` and `CREW.md`) and listed one by one,
//! ticked, because a rule can hold something private and the template goes to
//! every device the person has: a click leaves one out.
//!
//! Its face, its projects, its timers and its memory stay the bug's.

use super::dialog::{check_box, focus_ring, group_label};
use super::*;
use halterio_proto::hive::own_templates::{
    MAX_OWN_TEMPLATES, OWN_DESCRIPTION_CHARS, OWN_NAME_CHARS, OWN_RULE_CHARS, OwnTemplate, rules_of,
};

pub(super) const SAVE_LABEL: &str = "Save as template…";
const CARD_WIDTH: f32 = 460.0;
const TOO_MANY_RULES: &str =
    "These rules are too long for a template: at most 40, and 10 KB. Leave some out.";
const LONG_RULE: &str = "A rule longer than 400 characters doesn’t fit in a template. Leave it out, or shorten it in the bug’s rules first.";

/// One rule and whether it goes into the template.
#[derive(Clone, Debug, PartialEq)]
struct Rule {
    text: String,
    kept: bool,
}

/// The bug's two rule files, as far as they were read.
#[derive(Clone, Debug, PartialEq)]
enum Rules {
    Reading,
    /// Why they couldn't be read.
    Failed(SharedString),
    Read {
        rules: Vec<Rule>,
        crew: Vec<Rule>,
    },
}

pub(super) struct SaveTemplate {
    chat_id: String,
    /// The template's id, made when the dialog opens: a second Save after a
    /// reply that got lost writes the same one.
    id: String,
    name: Entity<ComposerInput>,
    description: Entity<ComposerInput>,
    purpose: Entity<ComposerInput>,
    rules: Rules,
    saving: bool,
    error: Option<SharedString>,
    focus_pending: bool,
    root_focus: FocusHandle,
    end_focus: FocusHandle,
    _events: Vec<Subscription>,
}

/// What `saveHiveTemplate` is sent for `template`.
pub(super) fn save_params(template: &OwnTemplate) -> serde_json::Value {
    serde_json::json!({
        "op": "saveHiveTemplate",
        "id": template.id,
        "name": template.name,
        "description": template.description,
        "purpose": template.purpose,
        "rules": template.rules,
        "crew": template.crew,
    })
}

/// The text of a rule file in `HiveFiles`' reply. A bug that never wrote one
/// has none: its host says there is no such file, or lists an empty home.
fn file_text(
    reply: Result<serde_json::Value, halterio_rpc::RpcError>,
) -> Result<String, halterio_rpc::RpcError> {
    match reply {
        Ok(reply) => Ok(reply["content"].as_str().unwrap_or_default().to_owned()),
        Err(error) if error.to_string().contains("There is no file") => Ok(String::new()),
        Err(error) => Err(error),
    }
}

/// An older host's refusal, with what to do about it.
fn outdated(computer: &str) -> String {
    let mut chars = computer.chars();
    let computer: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "The bug’s computer".into(),
    };
    format!(
        "{computer} has an older Halterio that can’t read a bug’s rules. Update it, then try again."
    )
}

/// Why `template` can't be saved as it is, in words that say what to do.
fn problem(template: &OwnTemplate, others: usize) -> Option<String> {
    if others >= MAX_OWN_TEMPLATES {
        return Some(format!(
            "You have {MAX_OWN_TEMPLATES} templates, the most there can be. Remove one in New bug first."
        ));
    }
    let long = |text: &str, max: usize| text.trim().chars().count() > max;
    if long(&template.name, OWN_NAME_CHARS) {
        return Some(format!(
            "A template’s name has at most {OWN_NAME_CHARS} characters."
        ));
    }
    if long(&template.description, OWN_DESCRIPTION_CHARS) {
        return Some(format!(
            "The line about it has at most {OWN_DESCRIPTION_CHARS} characters."
        ));
    }
    if template
        .rules
        .iter()
        .chain(&template.crew)
        .any(|rule| long(rule, OWN_RULE_CHARS))
    {
        return Some(LONG_RULE.into());
    }
    match template.validate() {
        Ok(_) => None,
        // An empty name leaves the button dimmed, as in New bug.
        Err(_) if template.name.trim().is_empty() => None,
        Err(_) => Some(TOO_MANY_RULES.into()),
    }
}

/// Whether the bug's menu offers it: this computer's engine keeps templates.
pub(super) fn offered(state: &AppState) -> bool {
    state.engine().is_some() && dialog::knows_looks(state)
}

impl SaveTemplate {
    /// The template as the dialog has it now, with the ticked rules.
    fn template(&self, cx: &App) -> OwnTemplate {
        let kept = |rules: &[Rule]| -> Vec<String> {
            rules
                .iter()
                .filter(|rule| rule.kept)
                .map(|rule| rule.text.clone())
                .collect()
        };
        let (rules, crew) = match &self.rules {
            Rules::Read { rules, crew } => (kept(rules), kept(crew)),
            _ => Default::default(),
        };
        let text = |input: &Entity<ComposerInput>| input.read(cx).text().trim().to_owned();
        OwnTemplate {
            id: self.id.clone(),
            name: text(&self.name),
            description: text(&self.description),
            purpose: text(&self.purpose),
            rules,
            crew,
            created_at: Utc::now(),
        }
    }
}

impl Shell {
    /// Open the dialog for the bug `chat_id` and read its rules.
    pub(super) fn open_save_template(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let (name, purpose) = {
            let state = self.state.read(cx);
            let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
                return;
            };
            let purpose = halterio_proto::hive::bug(&state.sidebar_preferences.hive, &chat_id)
                .and_then(|bug| bug.purpose.clone());
            (chat.title.clone().unwrap_or_default(), purpose)
        };
        let mut events = Vec::new();
        let mut field = |ask: &'static str, text: String| {
            let input = cx.new(|cx| ComposerInput::new(ask, cx).with_tab_stop());
            input.update(cx, |input, cx| input.set_text(text, cx));
            events.push(cx.subscribe(&input, |this: &mut Shell, _, event, cx| {
                match event {
                    ComposerInputEvent::Submitted => this.submit_save_template(cx),
                    ComposerInputEvent::Edited => {
                        if let Some(dialog) = this.hive.save_template.as_mut() {
                            dialog.error = None;
                        }
                    }
                    _ => {}
                }
                cx.notify();
            }));
            input
        };
        let name = field("Name", name);
        let description = field("A line about it (optional)", String::new());
        let purpose = field("What is it for? (optional)", purpose.unwrap_or_default());
        self.hive.menu = None;
        self.hive.save_template = Some(SaveTemplate {
            chat_id,
            id: format!("my-{}", uuid::Uuid::new_v4()),
            name,
            description,
            purpose,
            rules: Rules::Reading,
            saving: false,
            error: None,
            focus_pending: true,
            root_focus: cx.focus_handle(),
            end_focus: cx.focus_handle(),
            _events: events,
        });
        self.read_template_rules(cx);
        cx.notify();
    }

    /// Both rule files from the bug's own computer. A reply that finds
    /// another dialog open, or none, is dropped.
    fn read_template_rules(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.hive.save_template.as_mut() else {
            return;
        };
        dialog.rules = Rules::Reading;
        let (id, chat_id) = (dialog.id.clone(), dialog.chat_id.clone());
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.set_template_rules(&id, Rules::Failed(message.into()), cx);
            return;
        };
        let rules = self.hive_files_params(&chat_id, Some("RULES.md"), cx);
        let crew = self.hive_files_params(&chat_id, Some("CREW.md"), cx);
        let computer = {
            let state = self.state.read(cx);
            let device = state
                .chats
                .iter()
                .find(|chat| chat.id == chat_id)
                .map(|chat| chat.device_id.clone())
                .unwrap_or_default();
            host_line::place(state, &device)
        };
        cx.spawn(async move |this, cx| {
            let read = async {
                let client = engine.client();
                let rules = file_text(client.call(methods::HIVE_FILES, rules).await)?;
                let crew = file_text(client.call(methods::HIVE_FILES, crew).await)?;
                Ok::<_, halterio_rpc::RpcError>((rules, crew))
            }
            .await;
            let ticked = |file: &str| -> Vec<Rule> {
                rules_of(file)
                    .into_iter()
                    .map(|text| Rule { text, kept: true })
                    .collect()
            };
            let rules = match read {
                Ok((rules, crew)) => Rules::Read {
                    rules: ticked(&rules),
                    crew: ticked(&crew),
                },
                Err(error)
                    if crate::user_error::classify_rpc(&error)
                        == crate::user_error::Cause::Outdated =>
                {
                    crate::user_error::log("read the bug’s rules", &error);
                    Rules::Failed(outdated(&computer).into())
                }
                Err(error) => {
                    Rules::Failed(crate::user_error::rpc("read the bug’s rules", &error).into())
                }
            };
            this.update(cx, |shell, cx| shell.set_template_rules(&id, rules, cx))
                .ok();
        })
        .detach();
    }

    fn set_template_rules(&mut self, id: &str, rules: Rules, cx: &mut Context<Self>) {
        if let Some(dialog) = self.hive.save_template.as_mut()
            && dialog.id == id
        {
            dialog.rules = rules;
            cx.notify();
        }
    }

    /// Leave a rule out, or put it back.
    fn toggle_template_rule(&mut self, crew: bool, ix: usize, cx: &mut Context<Self>) {
        if let Some(dialog) = self.hive.save_template.as_mut()
            && !dialog.saving
            && let Rules::Read {
                rules,
                crew: crew_rules,
            } = &mut dialog.rules
            && let Some(rule) = if crew { crew_rules } else { rules }.get_mut(ix)
        {
            rule.kept = !rule.kept;
            dialog.error = None;
        }
        cx.notify();
    }

    /// What stops the dialog's template from being saved.
    fn template_problem(&self, cx: &App) -> Option<String> {
        let dialog = self.hive.save_template.as_ref()?;
        let others = self.state.read(cx).sidebar_preferences.hive_templates.len();
        problem(&dialog.template(cx), others)
    }

    fn submit_save_template(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.hive.save_template.as_ref() else {
            return;
        };
        let ready = !dialog.saving && matches!(dialog.rules, Rules::Read { .. });
        if !ready || self.template_problem(cx).is_some() {
            return;
        }
        // An empty name: nothing to say yet.
        let Ok(template) = dialog.template(cx).validate() else {
            return;
        };
        let engine = self.state.read(cx).engine().cloned();
        let unavailable = crate::user_error::engine_unavailable(self.state.read(cx));
        let Some(dialog) = self.hive.save_template.as_mut() else {
            return;
        };
        let Some(engine) = engine else {
            dialog.error = Some(unavailable.into());
            cx.notify();
            return;
        };
        dialog.saving = true;
        dialog.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let saved = engine
                .client()
                .call(methods::MUTATE, save_params(&template))
                .await;
            this.update(cx, |shell, cx| {
                let open = shell
                    .hive
                    .save_template
                    .as_mut()
                    .filter(|dialog| dialog.id == template.id);
                match saved {
                    Ok(_) => {
                        if open.is_some() {
                            shell.hive.save_template = None;
                        }
                        let message =
                            format!("Saved the template “{}”. New bug offers it.", template.name);
                        shell.show_notice(crate::toast::ToastKind::Success, message, cx);
                        // Until the preferences watch says the same.
                        shell.state.update(cx, |state, cx| {
                            let own = &mut state.sidebar_preferences.hive_templates;
                            if !own.iter().any(|kept| kept.id == template.id) {
                                own.push(template);
                            }
                            cx.notify();
                        });
                    }
                    Err(error) => {
                        let message = crate::user_error::rpc("save the template", &error);
                        match open {
                            Some(dialog) => {
                                dialog.saving = false;
                                dialog.error = Some(message.into());
                            }
                            None => shell.show_notice(crate::toast::ToastKind::Error, message, cx),
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Escape, ✕ and Cancel. False when it wasn't open.
    pub(super) fn close_save_template(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.hive.save_template.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    fn render_template_rules(
        &self,
        label: &'static str,
        rules: &[Rule],
        crew: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if rules.is_empty() {
            return None;
        }
        let group = if crew { "crew" } else { "rule" };
        let rows = rules.iter().enumerate().map(|(ix, rule)| {
            let row = div()
                .id(SharedString::from(format!("template-{group}-{ix}")))
                .debug_selector(move || format!("template-{group}-{ix}"))
                .role(gpui::Role::CheckBox)
                .aria_label(rule.text.clone())
                .aria_toggled(rule.kept.into())
                .tab_index(0);
            focus_ring(row, theme, true)
                .px(px(8.0))
                .py(px(5.0))
                .gap(px(10.0))
                .flex()
                .flex_row()
                .items_start()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|el| el.bg(crate::theme::ink(0.06)))
                .child(div().pt(px(2.0)).child(check_box(theme, rule.kept)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(crate::typography::ui_rems(13.0))
                        .line_height(px(18.0))
                        .text_color(if rule.kept {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .child(rule.text.clone()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_template_rule(crew, ix, cx);
                }))
        });
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .child(group_label(theme, label).pb(px(4.0)))
                .child(div().mx(px(-8.0)).flex().flex_col().children(rows))
                .into_any_element(),
        )
    }

    /// The dialog, while it is open.
    pub(super) fn render_save_template(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let dialog = self.hive.save_template.as_mut()?;
        if std::mem::take(&mut dialog.focus_pending) {
            window.focus(&dialog.name.focus_handle(cx), cx);
        }
        let dialog = self.hive.save_template.as_ref()?;
        let quiet = |text: SharedString| {
            div()
                .flex_none()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(px(17.0))
                .text_color(theme.text_muted)
                .child(text)
        };
        let field = |input: &Entity<ComposerInput>| {
            popover::dialog_field(input.clone().into_any_element()).flex_none()
        };
        let mut body = div()
            .id("save-template-body")
            .flex_1()
            .min_h_0()
            .mx(px(-4.0))
            .px(px(4.0))
            .py(px(12.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(field(&dialog.name))
            .child(field(&dialog.description))
            .child(field(&dialog.purpose));
        let ready = matches!(dialog.rules, Rules::Read { .. });
        body = match &dialog.rules {
            Rules::Reading => body.child(quiet("Reading its rules…".into())),
            Rules::Failed(message) => body.child(
                div()
                    .debug_selector(|| "save-template-unread".into())
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .text_color(theme.danger)
                            .child(message.clone()),
                    )
                    .child(
                        crate::settings::widgets::text_action(
                            &theme,
                            crate::settings::widgets::ActionTone::Filled,
                            "Try again",
                        )
                        .id("save-template-retry")
                        .debug_selector(|| "save-template-retry".into())
                        .on_click(cx.listener(|this, _, _, cx| this.read_template_rules(cx))),
                    ),
            ),
            Rules::Read { rules, crew } if rules.is_empty() && crew.is_empty() => body.child(
                quiet("It has no rules yet, so the template only keeps what it is for.".into()),
            ),
            Rules::Read { rules, crew } => body
                .children(self.render_template_rules("Its rules", rules, false, &theme, cx))
                .children(self.render_template_rules("Its crew’s rules", crew, true, &theme, cx)),
        };
        let has_rules = matches!(&dialog.rules,
            Rules::Read { rules, crew } if !rules.is_empty() || !crew.is_empty());
        let state = self.state.read(cx);
        let reach = if state.synced() {
            "The template is on all your devices."
        } else if state.signed_in() {
            "The template stays in Local, on this computer."
        } else {
            "Once you sign in, the template is on all your devices."
        };
        let note = if has_rules {
            format!("{reach} Rules can hold private things: untick what shouldn’t go with it.")
        } else {
            reach.to_owned()
        };
        let problem = self.template_problem(cx).filter(|_| ready);
        let valid = ready
            && !dialog.saving
            && problem.is_none()
            && !dialog.name.read(cx).text().trim().is_empty();
        let error = dialog.error.clone().or(problem.map(Into::into));
        let card = popover::dialog_card(&theme)
            .id("save-template-card")
            .debug_selector(|| "save-template".into())
            .role(gpui::Role::Dialog)
            .aria_label("Save as template")
            .track_focus(&dialog.root_focus)
            .tab_group()
            .tab_stop(false)
            .w(px(CARD_WIDTH))
            .max_h(viewport.height - px(32.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let Some(dialog) = this.hive.save_template.as_ref() else {
                    return;
                };
                match event.keystroke.key.as_str() {
                    "escape" => {
                        this.close_save_template(cx);
                    }
                    "tab" => move_settings_focus(
                        &dialog.root_focus,
                        &dialog.end_focus,
                        event.keystroke.modifiers.shift,
                        window,
                        cx,
                    ),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(popover::dialog_title(&theme, "Save as template").flex_none())
            .child(body)
            .child(
                quiet(note.into())
                    .mt(px(8.0))
                    .debug_selector(|| "save-template-note".into()),
            )
            .children(error.map(|error| {
                div()
                    .id("save-template-error")
                    .debug_selector(|| "save-template-error".into())
                    .role(gpui::Role::Alert)
                    .aria_label(error.clone())
                    .flex_none()
                    .mt(px(8.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.danger)
                    .child(error)
            }))
            .child(
                div()
                    .flex_none()
                    .mt(px(14.0))
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "save-template-cancel")
                            .id("save-template-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_save_template(cx);
                            })),
                    )
                    .child(
                        popover::btn_primary(
                            &theme,
                            if dialog.saving { "Saving…" } else { "Save" },
                        )
                        .id("save-template-confirm")
                        .debug_selector(|| "save-template-confirm".into())
                        .opacity(if valid { 1.0 } else { 0.5 })
                        .on_click(cx.listener(|this, _, _, cx| this.submit_save_template(cx))),
                    ),
            )
            .child(
                div()
                    .id("save-template-end")
                    .track_focus(&dialog.end_focus)
                    .tab_index(0)
                    .tab_stop(false),
            );
        Some(popover::modal(
            "save-template",
            viewport,
            card.into_any_element(),
        ))
    }

    /// Fixture hook: the dialog for `chat_id` with these files read.
    pub fn fixture_save_template(
        &mut self,
        chat_id: String,
        rules: &str,
        crew: &str,
        cx: &mut Context<Self>,
    ) {
        self.open_save_template(chat_id, cx);
        let ticked = |file: &str| -> Vec<Rule> {
            rules_of(file)
                .into_iter()
                .map(|text| Rule { text, kept: true })
                .collect()
        };
        let mut read = ticked(rules);
        if let Some(last) = read.last_mut() {
            last.kept = false;
        }
        if let Some(dialog) = self.hive.save_template.as_mut() {
            dialog.rules = Rules::Read {
                rules: read,
                crew: ticked(crew),
            };
        }
        cx.notify();
    }
}

#[cfg(test)]
impl Shell {
    /// Tests: why the rules couldn't be read.
    pub(super) fn save_template_unread(&self) -> Option<String> {
        match &self.hive.save_template.as_ref()?.rules {
            Rules::Failed(message) => Some(message.to_string()),
            _ => None,
        }
    }
}
