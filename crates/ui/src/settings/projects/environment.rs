//! Settings → Projects → New worktrees and Variables (IM17,
//! docs/design/worktree-environment.md), for the project's checkout on this
//! computer.
//!
//! - New worktrees: whether the checkout has a `.worktreeinclude`, and a
//!   button that writes one holding `.env*`.
//! - Variables: names and masked values, set for the project's agents,
//!   terminals and Actions on this computer. A value is fetched only when
//!   the person reveals it (`RevealProjectVariable`), kept in memory while
//!   the page shows that project, and never drawn otherwise.

use std::collections::HashMap;

use gpui::{AnyElement, Context, Entity, SharedString, Subscription, Task, div, prelude::*, px};
use halterio_proto::worktree_env::{ProjectEnvironmentSnapshot, ProjectVariable, parse_dotenv};
use halterio_rpc::methods;

use super::{ProjectRow, ProjectsPage};
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover;
use crate::settings::widgets::{self, ActionTone};
use crate::theme::Theme;

const MASK: &str = "••••••••";

/// The open add or edit row.
pub(crate) struct VariableEditor {
    /// The name being edited; `None` adds one.
    original: Option<String>,
    name: Entity<ComposerInput>,
    value: Entity<ComposerInput>,
    error: Option<String>,
    _events: [Subscription; 2],
}

#[derive(Default)]
pub(crate) struct EnvironmentState {
    /// The checkout the rest describes.
    space: Option<String>,
    snapshot: Option<ProjectEnvironmentSnapshot>,
    revealed: HashMap<String, String>,
    editor: Option<VariableEditor>,
    confirm_remove: Option<String>,
    /// What the last import did.
    notice: Option<String>,
    error: Option<String>,
    task: Option<Task<()>>,
    /// A fixture: no engine, nothing loads.
    fixture: bool,
}

impl ProjectsPage {
    /// Fixtures: show `snapshot` with `revealed` values, and the add row open
    /// when `adding`.
    pub fn fixture_environment(
        &mut self,
        snapshot: ProjectEnvironmentSnapshot,
        revealed: Vec<(String, String)>,
        adding: bool,
        cx: &mut Context<Self>,
    ) {
        self.environment = EnvironmentState {
            space: Some(snapshot.space_id.clone()),
            snapshot: Some(snapshot),
            revealed: revealed.into_iter().collect(),
            fixture: true,
            ..Default::default()
        };
        if adding {
            self.open_variable_editor(None, cx);
            if let Some(editor) = &self.environment.editor {
                editor
                    .name
                    .update(cx, |input, cx| input.set_text("SENTRY_DSN", cx));
                editor
                    .value
                    .update(cx, |input, cx| input.set_text("not-a-real-value", cx));
            }
        }
        cx.notify();
    }

    /// Load the checkout's names when the page moves to another project.
    fn sync_environment(&mut self, local: Option<&str>, cx: &mut Context<Self>) {
        if self.environment.fixture || self.environment.space.as_deref() == local {
            return;
        }
        self.environment = EnvironmentState {
            space: local.map(str::to_string),
            ..Default::default()
        };
        if let Some(space) = local {
            self.call_environment(
                methods::GET_PROJECT_ENVIRONMENT,
                serde_json::json!({ "spaceId": space }),
                "load the project’s variables",
                cx,
            );
        }
    }

    /// Call one of the environment methods that answer a snapshot.
    fn call_environment(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        action: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.environment.fixture {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.environment.error =
                Some(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        let space = self.environment.space.clone();
        self.environment.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            this.update(cx, |page, cx| {
                if page.environment.space != space {
                    return;
                }
                match result.map(serde_json::from_value::<ProjectEnvironmentSnapshot>) {
                    Ok(Ok(snapshot)) => {
                        let names = &snapshot.variables;
                        page.environment
                            .revealed
                            .retain(|name, _| names.contains(name));
                        page.environment.snapshot = Some(snapshot);
                        page.environment.error = None;
                    }
                    Ok(Err(error)) => {
                        page.environment.error = Some(crate::user_error::describe(action, error));
                    }
                    Err(error) => {
                        let message = crate::user_error::rpc(action, &error);
                        match page.environment.editor.as_mut() {
                            Some(editor) if method == methods::SET_PROJECT_VARIABLES => {
                                editor.error = Some(message);
                                cx.notify();
                                return;
                            }
                            _ => page.environment.error = Some(message),
                        }
                    }
                }
                if method == methods::SET_PROJECT_VARIABLES {
                    page.environment.editor = None;
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn create_worktree_include(&mut self, cx: &mut Context<Self>) {
        let Some(space) = self.environment.space.clone() else {
            return;
        };
        self.call_environment(
            methods::CREATE_WORKTREE_INCLUDE,
            serde_json::json!({ "spaceId": space }),
            "create the .worktreeinclude",
            cx,
        );
    }

    fn set_variables(
        &mut self,
        set: Vec<ProjectVariable>,
        remove: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.environment.space.clone() else {
            return;
        };
        for variable in &set {
            self.environment.revealed.remove(&variable.name);
        }
        self.call_environment(
            methods::SET_PROJECT_VARIABLES,
            serde_json::json!({ "spaceId": space, "set": set, "remove": remove }),
            "save the variable",
            cx,
        );
    }

    fn toggle_reveal(&mut self, name: String, cx: &mut Context<Self>) {
        if self.environment.revealed.remove(&name).is_some() {
            cx.notify();
            return;
        }
        let (Some(space), Some(engine)) = (
            self.environment.space.clone(),
            self.state.read(cx).engine().cloned(),
        ) else {
            return;
        };
        let params = serde_json::json!({ "spaceId": space, "name": name });
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::REVEAL_PROJECT_VARIABLE, params)
                .await;
            this.update(cx, |page, cx| {
                if page.environment.space.as_deref() != Some(space.as_str()) {
                    return;
                }
                match result {
                    Ok(value) => {
                        let value = value["value"].as_str().unwrap_or_default().to_string();
                        page.environment.revealed.insert(name, value);
                    }
                    Err(error) => {
                        page.environment.error =
                            Some(crate::user_error::rpc("show the variable", &error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_variable_editor(&mut self, original: Option<String>, cx: &mut Context<Self>) {
        let placeholder = if original.is_some() {
            "Leave empty to keep the value"
        } else {
            "Value"
        };
        let name = cx.new(|cx| ComposerInput::new("NAME", cx).with_single_line());
        let value = cx.new(|cx| {
            ComposerInput::new(placeholder, cx)
                .with_single_line()
                .with_masked()
        });
        if let Some(original) = &original {
            name.update(cx, |input, cx| input.set_text(original.clone(), cx));
        }
        let on_event = |page: &mut Self,
                        _: Entity<ComposerInput>,
                        event: &ComposerInputEvent,
                        cx: &mut Context<Self>| {
            match event {
                ComposerInputEvent::Submitted | ComposerInputEvent::ModifiedSubmitted => {
                    page.save_variable(cx)
                }
                ComposerInputEvent::Edited => {
                    if let Some(editor) = page.environment.editor.as_mut() {
                        editor.error = None;
                    }
                    cx.notify();
                }
                _ => {}
            }
        };
        let events = [
            cx.subscribe(&name, on_event),
            cx.subscribe(&value, on_event),
        ];
        self.environment.confirm_remove = None;
        self.environment.notice = None;
        self.environment.editor = Some(VariableEditor {
            original,
            name,
            value,
            error: None,
            _events: events,
        });
        cx.notify();
    }

    fn save_variable(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.environment.editor.as_mut() else {
            return;
        };
        let name = editor.name.read(cx).text().trim().to_string();
        let value = editor.value.read(cx).text().to_string();
        if let Err(error) = halterio_proto::worktree_env::check_variable_name(&name)
            .and_then(|()| halterio_proto::worktree_env::check_variable_value(&value))
        {
            editor.error = Some(error);
            cx.notify();
            return;
        }
        let original = editor.original.clone();
        let renamed = original.as_ref().filter(|old| **old != name).cloned();
        if original.is_some() && value.is_empty() {
            // Keep the value: a rename moves it, an unchanged name is done.
            match renamed {
                None => {
                    self.environment.editor = None;
                    cx.notify();
                }
                Some(old) => self.rename_keeping_value(old, name, cx),
            }
            return;
        }
        self.set_variables(
            vec![ProjectVariable { name, value }],
            renamed.into_iter().collect(),
            cx,
        );
    }

    fn rename_keeping_value(&mut self, old: String, new: String, cx: &mut Context<Self>) {
        let (Some(space), Some(engine)) = (
            self.environment.space.clone(),
            self.state.read(cx).engine().cloned(),
        ) else {
            return;
        };
        let params = serde_json::json!({ "spaceId": space, "name": old });
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::REVEAL_PROJECT_VARIABLE, params)
                .await;
            this.update(cx, |page, cx| match result {
                Ok(value) => {
                    let value = value["value"].as_str().unwrap_or_default().to_string();
                    page.set_variables(vec![ProjectVariable { name: new, value }], vec![old], cx);
                }
                Err(error) => {
                    if let Some(editor) = page.environment.editor.as_mut() {
                        editor.error = Some(crate::user_error::rpc("rename the variable", &error));
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn remove_variable(&mut self, name: String, cx: &mut Context<Self>) {
        self.environment.confirm_remove = None;
        self.environment.revealed.remove(&name);
        let Some(space) = self.environment.space.clone() else {
            return;
        };
        self.call_environment(
            methods::SET_PROJECT_VARIABLES,
            serde_json::json!({ "spaceId": space, "remove": [name] }),
            "remove the variable",
            cx,
        );
    }

    /// Read a `.env` file on this computer and set every pair in it.
    fn import_dotenv(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let parsed = std::fs::read_to_string(&path)
                .map_err(|error| crate::user_error::describe("read the .env file", error))
                .and_then(|text| {
                    parse_dotenv(&text).map_err(|error| format!("Couldn’t import it. {error}."))
                });
            this.update(cx, |page, cx| match parsed {
                Ok(pairs) if pairs.is_empty() => {
                    page.environment.notice = Some("That file sets no variables.".into());
                    cx.notify();
                }
                Ok(pairs) => {
                    let count = pairs.len();
                    page.environment.notice = Some(if count == 1 {
                        "Imported 1 variable.".into()
                    } else {
                        format!("Imported {count} variables.")
                    });
                    page.set_variables(pairs, Vec::new(), cx);
                }
                Err(error) => {
                    page.environment.error = Some(error);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The two sections, for the project's checkout on this computer.
    pub(super) fn render_environment(
        &mut self,
        theme: &Theme,
        current: &ProjectRow,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let local = current.local_space.clone();
        self.sync_environment(local.as_deref(), cx);
        if local.is_none() {
            let card = widgets::section_card(theme).mt_0().child(
                widgets::card_row(theme, true).child(
                    div()
                        .flex_1()
                        .child(widgets::row_title(theme, "Variables and worktree files"))
                        .child(meta(
                            theme,
                            "This project has no checkout on this computer. Set them on the \
                             computer that has one.",
                        )),
                ),
            );
            return vec![widgets::section(theme, "Variables", card).into_any_element()];
        }
        vec![
            self.render_worktree_include(theme, cx),
            self.render_variables(theme, cx),
        ]
    }

    fn render_worktree_include(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let exists = self
            .environment
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.worktree_include);
        let copy = match exists {
            Some(true) => {
                "This project has a .worktreeinclude. The files it names, such as .env, are \
                 copied from this checkout into each new worktree."
            }
            _ => {
                "Name files such as .env in a .worktreeinclude at the project’s root to copy them \
                 from this checkout into each new worktree. Files Git tracks are never copied."
            }
        };
        let trailing = match exists {
            Some(true) => widgets::badge(theme, "Set up").into_any_element(),
            Some(false) => {
                widgets::text_action(theme, ActionTone::Filled, "Create .worktreeinclude")
                    .id("projects-create-worktreeinclude")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(|page, _, _, cx| page.create_worktree_include(cx)))
                    .into_any_element()
            }
            None => div().into_any_element(),
        };
        let card = widgets::section_card(theme).mt_0().child(
            widgets::card_row(theme, true)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .child(widgets::row_title(theme, "Copy files into new worktrees"))
                        .child(meta(theme, copy)),
                )
                .child(div().flex_none().child(trailing)),
        );
        widgets::section(theme, "New worktrees", card).into_any_element()
    }

    fn render_variables(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let names = self
            .environment
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.variables.clone())
            .unwrap_or_default();
        let adding = self
            .environment
            .editor
            .as_ref()
            .is_some_and(|editor| editor.original.is_none());
        let header = widgets::card_row(theme, true)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(theme, "Project variables"))
                    .child(meta(
                        theme,
                        "Set for this project’s agents, terminals and Actions on this computer, \
                         and kept on it. Changes apply to the next turn and terminal.",
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        widgets::text_action(theme, ActionTone::Quiet, "Import from a .env file")
                            .id("projects-import-dotenv")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(|page, _, _, cx| page.import_dotenv(cx))),
                    )
                    .child(
                        widgets::text_action(theme, ActionTone::Filled, "Add variable")
                            .id("projects-add-variable")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(
                                cx.listener(|page, _, _, cx| page.open_variable_editor(None, cx)),
                            ),
                    ),
            );
        let mut card = widgets::section_card(theme).mt_0().child(header);
        if adding {
            card = card.child(self.render_editor(theme, cx));
        }
        for name in &names {
            let editing = self
                .environment
                .editor
                .as_ref()
                .is_some_and(|editor| editor.original.as_ref() == Some(name));
            card = card.child(if editing {
                self.render_editor(theme, cx)
            } else {
                self.render_variable_row(theme, name, cx)
            });
        }
        if names.is_empty() && !adding && self.environment.snapshot.is_some() {
            card = card.child(widgets::card_row(theme, false).child(meta(
                theme,
                "No variables yet. Add one, or import a .env file.",
            )));
        }
        let mut section = widgets::section(theme, "Variables", card);
        if let Some(notice) = self.environment.notice.clone() {
            section = section.child(widgets::section_footnote(
                theme,
                notice,
                "The values are on this computer only.",
            ));
        }
        if let Some(error) = self.environment.error.clone() {
            section = section.child(widgets::error_strip(theme, error));
        }
        section.into_any_element()
    }

    fn render_variable_row(
        &mut self,
        theme: &Theme,
        name: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let revealed = self.environment.revealed.get(name).cloned();
        let confirming = self.environment.confirm_remove.as_deref() == Some(name);
        let id = |what: &str| SharedString::from(format!("projects-variable-{what}-{name}"));
        let value = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .font_family(theme.font_mono.clone())
            .text_size(crate::typography::ui_rems(12.5))
            .text_color(theme.text_muted)
            .child(SharedString::from(
                revealed.clone().unwrap_or_else(|| MASK.to_string()),
            ));
        let mut actions = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0));
        if confirming {
            let remove = name.to_string();
            actions = actions
                .child(
                    widgets::text_action(theme, ActionTone::Quiet, "Cancel")
                        .id(id("cancel"))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.environment.confirm_remove = None;
                            cx.notify();
                        })),
                )
                .child(
                    widgets::text_action(theme, ActionTone::Danger, "Remove")
                        .id(id("remove-confirm"))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.remove_variable(remove.clone(), cx)
                        })),
                );
        } else {
            let (reveal, edit, remove) = (name.to_string(), name.to_string(), name.to_string());
            actions = actions
                .child(
                    widgets::text_action(
                        theme,
                        ActionTone::Quiet,
                        if revealed.is_some() { "Hide" } else { "Show" },
                    )
                    .id(id("reveal"))
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .on_click(
                        cx.listener(move |page, _, _, cx| page.toggle_reveal(reveal.clone(), cx)),
                    ),
                )
                .child(
                    widgets::text_action(theme, ActionTone::Quiet, "Edit")
                        .id(id("edit"))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.open_variable_editor(Some(edit.clone()), cx)
                        })),
                )
                .child(
                    widgets::text_action(theme, ActionTone::QuietDanger, "Remove")
                        .id(id("remove"))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.environment.confirm_remove = Some(remove.clone());
                            cx.notify();
                        })),
                );
        }
        widgets::card_row(theme, false)
            .gap(px(12.0))
            .child(
                div()
                    .w(px(200.0))
                    .flex_none()
                    .truncate()
                    .font_family(theme.font_mono.clone())
                    .text_size(crate::typography::ui_rems(12.5))
                    .text_color(theme.text)
                    .child(SharedString::from(name.to_string())),
            )
            .child(value)
            .child(actions)
            .into_any_element()
    }

    fn render_editor(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(editor) = self.environment.editor.as_ref() else {
            return div().into_any_element();
        };
        let error = editor.error.clone();
        let row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .w(px(200.0))
                    .flex_none()
                    .font_family(theme.font_mono.clone())
                    .child(popover::dialog_field(
                        editor.name.clone().into_any_element(),
                    )),
            )
            .child(div().flex_1().min_w(px(120.0)).child(popover::dialog_field(
                editor.value.clone().into_any_element(),
            )))
            .child(
                widgets::text_action(theme, ActionTone::Quiet, "Cancel")
                    .id("projects-variable-editor-cancel")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.environment.editor = None;
                        cx.notify();
                    })),
            )
            .child(
                widgets::text_action(theme, ActionTone::Solid, "Save")
                    .id("projects-variable-editor-save")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .on_click(cx.listener(|page, _, _, cx| page.save_variable(cx))),
            );
        widgets::card_row(theme, false)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(row)
                    .when_some(error, |column, error| {
                        column.child(
                            div()
                                .text_size(crate::typography::ui_rems(12.0))
                                .text_color(theme.danger)
                                .child(SharedString::from(error)),
                        )
                    }),
            )
            .into_any_element()
    }
}

fn meta(theme: &Theme, text: &'static str) -> gpui::Div {
    widgets::meta_line(theme, vec![div().child(text).into_any_element()])
}
