//! Settings → Connectors (IM9, docs/design/connectors.md): MCP servers this
//! computer starts for every new session (Slack, Sentry, Notion or any stdio
//! server with a token), each with the projects it is off in.
//!
//! The page always addresses this computer's own engine. A token is typed
//! into a masked field, sent once with `SaveConnector` and never shown
//! again: the engine's views carry it empty with a `ready` flag.

use gpui::{
    AnyElement, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use halterio_proto::automations::{AutomationTool, split_command, tool_from_preset, tool_preset};
use halterio_proto::connectors::{Connector, ConnectorsSnapshot, connector_presets};
use halterio_rpc::methods;
use serde_json::json;

use crate::automations::glyphs;
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover::{self, Loadable};
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

const SUBTITLE: &str = "MCP servers every new session on this computer gets, whichever agent \
                        it runs. Tokens stay on this computer, readable by you alone, and are \
                        never shown again. Sessions already running keep the set they started \
                        with.";

/// The connector being set up or edited.
struct Draft {
    /// What it was, or the preset it starts from.
    base: Connector,
    new: bool,
    /// Custom servers: their name, command and the variable their token
    /// goes in.
    name: Entity<ComposerInput>,
    command: Entity<ComposerInput>,
    token_key: Entity<ComposerInput>,
    /// Masked, one per value it needs (a custom server's single token).
    secrets: Vec<(String, Entity<ComposerInput>)>,
    off_projects: Vec<String>,
    _subs: Vec<Subscription>,
}

impl Draft {
    fn custom(&self) -> bool {
        self.base.tool.kind == "custom"
    }
}

pub struct ConnectorsPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    snapshot: Loadable<ConnectorsSnapshot>,
    draft: Option<Draft>,
    busy: bool,
    error: Option<SharedString>,
    remove_confirm: Option<String>,
    task: Option<Task<()>>,
    _state: Subscription,
}

impl ConnectorsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        // Load once an engine is there (the page can open before it is).
        let subscription = cx.observe(&state, |page, _, cx| {
            if matches!(page.snapshot, Loadable::Idle) && page.state.read(cx).engine().is_some() {
                page.load(cx);
            }
            cx.notify();
        });
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            snapshot: Loadable::Idle,
            draft: None,
            busy: false,
            error: None,
            remove_confirm: None,
            task: None,
            _state: subscription,
        };
        if page.state.read(cx).engine().is_some() {
            page.load(cx);
        }
        page
    }

    /// For fixtures: show `snapshot` as the engine's reply.
    #[doc(hidden)]
    pub fn show_snapshot(&mut self, snapshot: ConnectorsSnapshot, cx: &mut Context<Self>) {
        self.task = None;
        self.busy = false;
        self.snapshot = Loadable::Ready(snapshot);
        cx.notify();
    }

    /// For fixtures: open the form of the connector named `name`, or a new
    /// one of `kind`.
    #[doc(hidden)]
    pub fn fixture_open(&mut self, name: Option<&str>, kind: &str, cx: &mut Context<Self>) {
        match name {
            Some(name) => self.edit(name, cx),
            None => self.add(kind, cx),
        }
    }

    fn connectors(&self) -> &[Connector] {
        self.snapshot
            .ready()
            .map(|s| s.connectors.as_slice())
            .unwrap_or_default()
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.snapshot, Loadable::Ready(_)) {
            self.snapshot = Loadable::Loading;
        }
        self.call(
            methods::LIST_CONNECTORS,
            json!({}),
            "load the connectors",
            false,
            cx,
        );
    }

    /// One call to this computer's engine; every one answers the snapshot.
    fn call(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        action: &'static str,
        close_draft: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.busy = true;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(method, params)
                .await
                .map_err(|error| crate::user_error::rpc(action, &error))
                .and_then(|value| {
                    serde_json::from_value::<ConnectorsSnapshot>(value)
                        .map_err(|error| crate::user_error::describe(action, error))
                });
            let _ = this.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(snapshot) => {
                        page.snapshot = Loadable::Ready(snapshot);
                        if close_draft {
                            page.close_draft(cx);
                        }
                    }
                    Err(message) => {
                        if !matches!(page.snapshot, Loadable::Ready(_)) {
                            page.snapshot = Loadable::Error(message.clone());
                        }
                        page.error = Some(message.into());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn input(
        placeholder: &str,
        masked: bool,
        text: String,
        subs: &mut Vec<Subscription>,
        cx: &mut Context<Self>,
    ) -> Entity<ComposerInput> {
        let entity = cx.new(|cx| {
            let input = ComposerInput::new(placeholder.to_string(), cx).with_single_line();
            if masked { input.with_masked() } else { input }
        });
        entity.update(cx, |i, cx| i.set_text(text, cx));
        subs.push(
            cx.subscribe(&entity, |_: &mut Self, _, _: &ComposerInputEvent, cx| {
                cx.notify()
            }),
        );
        entity
    }

    fn open_draft(&mut self, base: Connector, new: bool, cx: &mut Context<Self>) {
        let mut subs = Vec::new();
        let preset = tool_preset(&base.tool.kind);
        let saved = base.tool.ready && !new;
        let custom = base.tool.kind == "custom";
        let secrets = if custom {
            let key = base.tool.env.keys().next().cloned().unwrap_or_default();
            let placeholder = if saved && !key.is_empty() {
                "Token (saved; type to replace)"
            } else {
                "Token, if the server needs one"
            };
            vec![(
                key,
                Self::input(placeholder, true, String::new(), &mut subs, cx),
            )]
        } else {
            base.tool
                .env
                .keys()
                .map(|key| {
                    let label = preset
                        .and_then(|p| p.secrets.iter().find(|s| s.key == key))
                        .map(|s| s.label)
                        .unwrap_or(key.as_str());
                    let placeholder = if saved {
                        format!("{label} (saved; type to replace)")
                    } else {
                        label.to_string()
                    };
                    (
                        key.clone(),
                        Self::input(&placeholder, true, String::new(), &mut subs, cx),
                    )
                })
                .collect()
        };
        let command = command_text(&base.tool);
        let token_key = base.tool.env.keys().next().cloned().unwrap_or_default();
        self.draft = Some(Draft {
            name: Self::input(
                "name, lowercase",
                false,
                base.tool.name.clone(),
                &mut subs,
                cx,
            ),
            command: Self::input("npx -y my-mcp-server", false, command, &mut subs, cx),
            token_key: Self::input("GITHUB_TOKEN", false, token_key, &mut subs, cx),
            secrets,
            off_projects: base.off_projects.clone(),
            base,
            new,
            _subs: subs,
        });
        self.remove_confirm = None;
        cx.notify();
    }

    fn close_draft(&mut self, cx: &mut Context<Self>) {
        // Typed tokens don't outlive the form.
        if let Some(draft) = self.draft.take() {
            for (_, input) in &draft.secrets {
                input.update(cx, |i, cx| i.set_text(String::new(), cx));
            }
        }
        cx.notify();
    }

    fn add(&mut self, kind: &str, cx: &mut Context<Self>) {
        let tool = tool_from_preset(kind).unwrap_or_else(|| AutomationTool {
            kind: "custom".into(),
            name: String::new(),
            command: String::new(),
            args: Vec::new(),
            env: Default::default(),
            ready: false,
        });
        if kind != "custom" && self.connectors().iter().any(|c| c.tool.name == tool.name) {
            self.edit(&tool.name, cx);
            return;
        }
        let base = Connector {
            tool,
            enabled: true,
            off_projects: Vec::new(),
        };
        self.open_draft(base, true, cx);
    }

    fn edit(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(base) = self
            .connectors()
            .iter()
            .find(|c| c.tool.name == name)
            .cloned()
        else {
            return;
        };
        self.open_draft(base, false, cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_ref() else {
            return;
        };
        let mut connector = draft.base.clone();
        connector.off_projects = draft.off_projects.clone();
        if draft.custom() {
            let value = draft
                .secrets
                .first()
                .map(|(_, input)| input.read(cx).text().to_string())
                .unwrap_or_default();
            let taken: Vec<String> = self
                .connectors()
                .iter()
                .map(|c| c.tool.name.clone())
                .collect();
            match custom_connector(
                connector,
                &taken,
                draft.new.then(|| draft.name.read(cx).text().to_string()),
                draft.command.read(cx).text(),
                draft.token_key.read(cx).text(),
                value,
            ) {
                Ok(custom) => connector = custom,
                Err(message) => {
                    self.error = Some(message.into());
                    cx.notify();
                    return;
                }
            }
        } else {
            for (key, input) in &draft.secrets {
                connector
                    .tool
                    .env
                    .insert(key.clone(), input.read(cx).text().to_string());
            }
        }
        connector.tool.ready = false;
        self.call(
            methods::SAVE_CONNECTOR,
            json!({ "connector": connector }),
            "save the connector",
            true,
            cx,
        );
    }

    fn set_enabled(&mut self, name: &str, enabled: bool, cx: &mut Context<Self>) {
        let Some(mut connector) = self
            .connectors()
            .iter()
            .find(|c| c.tool.name == name)
            .cloned()
        else {
            return;
        };
        // Its values are empty in the view: the engine keeps the stored ones.
        connector.enabled = enabled;
        self.call(
            methods::SAVE_CONNECTOR,
            json!({ "connector": connector }),
            if enabled {
                "turn the connector on"
            } else {
                "turn the connector off"
            },
            false,
            cx,
        );
    }

    fn remove(&mut self, name: &str, cx: &mut Context<Self>) {
        self.remove_confirm = None;
        if self
            .draft
            .as_ref()
            .is_some_and(|d| d.base.tool.name == name)
        {
            self.close_draft(cx);
        }
        self.call(
            methods::REMOVE_CONNECTOR,
            json!({ "name": name }),
            "remove the connector",
            false,
            cx,
        );
    }

    fn toggle_project(&mut self, space_id: &str, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.as_mut() {
            if let Some(ix) = draft.off_projects.iter().position(|s| s == space_id) {
                draft.off_projects.remove(ix);
            } else {
                draft.off_projects.push(space_id.to_string());
            }
            cx.notify();
        }
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    /// This computer's projects: (space id, name).
    fn projects(&self, cx: &gpui::App) -> Vec<(String, String)> {
        let state = self.state.read(cx);
        let local = state.local_device_id.clone();
        state
            .spaces_sorted()
            .into_iter()
            .filter(|s| local.as_deref().is_none_or(|d| s.device_id == d))
            .map(|s| (s.id.clone(), s.display_name().to_string()))
            .collect()
    }

    fn render_row(
        &self,
        connector: &Connector,
        first: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = connector.tool.name.clone();
        let label = connector.tool.label();
        let (path, tint) = glyphs::tool(&connector.tool.kind, theme);
        let ready = connector.tool.ready;
        let enabled = connector.enabled;
        let (status, tone) = if !ready {
            ("Needs a token", theme.warning)
        } else if !enabled {
            ("Off", theme.text_muted)
        } else {
            ("Ready", theme.success)
        };
        let mut meta = vec![
            div()
                .font_family(theme.font_mono.clone())
                .child(SharedString::from(format!("{name}__…")))
                .into_any_element(),
        ];
        let off = connector.off_projects.len();
        if off > 0 {
            meta.push(
                div()
                    .child(SharedString::from(if off == 1 {
                        "Off in 1 project".to_string()
                    } else {
                        format!("Off in {off} projects")
                    }))
                    .into_any_element(),
            );
        }
        let editing = self
            .draft
            .as_ref()
            .is_some_and(|d| !d.new && d.base.tool.name == name);
        let confirming = self.remove_confirm.as_deref() == Some(name.as_str());
        let busy = self.busy;
        let mut actions = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .flex_none();
        let edit_name = name.clone();
        actions = actions.child(
            widgets::action_button(
                theme,
                if ready {
                    widgets::ActionTone::Quiet
                } else {
                    widgets::ActionTone::Filled
                },
            )
            .id(SharedString::from(format!("connector-edit-{name}")))
            .child(if editing {
                "Close"
            } else if ready {
                "Edit"
            } else {
                "Set up"
            })
            .on_click(cx.listener(move |page, _, _, cx| {
                if editing {
                    page.close_draft(cx);
                } else {
                    page.edit(&edit_name, cx);
                }
            })),
        );
        if ready {
            let toggle_name = name.clone();
            actions = actions.child(
                widgets::action_button(theme, widgets::ActionTone::Quiet)
                    .id(SharedString::from(format!("connector-toggle-{name}")))
                    .child(if enabled { "Turn off" } else { "Turn on" })
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if !busy {
                            page.set_enabled(&toggle_name, !enabled, cx);
                        }
                    })),
            );
        }
        let remove_name = name.clone();
        actions = actions.child(
            widgets::action_button(
                theme,
                if confirming {
                    widgets::ActionTone::Danger
                } else {
                    widgets::ActionTone::QuietDanger
                },
            )
            .id(SharedString::from(format!("connector-remove-{name}")))
            .child(if confirming {
                "Remove for good"
            } else {
                "Remove"
            })
            .on_click(cx.listener(move |page, _, _, cx| {
                if page.remove_confirm.as_deref() == Some(remove_name.as_str()) {
                    page.remove(&remove_name, cx);
                } else {
                    page.remove_confirm = Some(remove_name.clone());
                    cx.notify();
                }
            })),
        );
        let row = widgets::card_row(theme, first)
            .child(glyphs::tile(theme, path, tint, 28.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(widgets::row_title(theme, label))
                            .child(
                                div()
                                    .px(px(6.0))
                                    .rounded(px(5.0))
                                    .bg(tone.opacity(0.12))
                                    .text_size(crate::typography::ui_rems(11.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(tone)
                                    .child(status),
                            ),
                    )
                    .child(widgets::meta_line(theme, meta)),
            )
            .child(actions);
        let mut block = div().flex().flex_col().child(row);
        if editing {
            block = block.child(self.render_form(theme, cx));
        }
        block.into_any_element()
    }

    fn render_form(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(draft) = self.draft.as_ref() else {
            return div().into_any_element();
        };
        let custom = draft.custom();
        let preset = tool_preset(&draft.base.tool.kind);
        let field = |label: &str, control: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_muted)
                        .child(label.to_string()),
                )
                .child(control)
                .into_any_element()
        };
        let note = |text: &str| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(crate::typography::ui_rems(16.0))
                .text_color(theme.text_muted)
                .child(text.to_string())
                .into_any_element()
        };
        let mut form = div()
            .mx(px(16.0))
            .ml(px(60.0))
            .pb(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0));
        if let Some(preset) = preset {
            form = form.child(note(preset.help));
        }
        if custom {
            if draft.new {
                form = form.child(field(
                    "Name",
                    popover::dialog_field(draft.name.clone().into_any_element()).into_any_element(),
                ));
            }
            form = form
                .child(field(
                    "Command",
                    popover::dialog_field(draft.command.clone().into_any_element())
                        .font_family(theme.font_mono.clone())
                        .into_any_element(),
                ))
                .child(field(
                    "Token variable",
                    popover::dialog_field(draft.token_key.clone().into_any_element())
                        .font_family(theme.font_mono.clone())
                        .into_any_element(),
                ));
            for (_, input) in &draft.secrets {
                form = form.child(field(
                    "Token",
                    popover::dialog_field(input.clone().into_any_element()).into_any_element(),
                ));
            }
            form = form.child(note(
                "Any stdio MCP server. Its tools reach agents as name__tool. The token goes \
                 in the variable you name, for the server alone.",
            ));
        } else {
            for (key, input) in &draft.secrets {
                let label = preset
                    .and_then(|p| p.secrets.iter().find(|s| s.key == key))
                    .map(|s| s.label.to_string())
                    .unwrap_or_else(|| key.clone());
                form = form.child(field(
                    &label,
                    popover::dialog_field(input.clone().into_any_element()).into_any_element(),
                ));
            }
        }
        let projects = self.projects(cx);
        if !projects.is_empty() {
            let mut list = div().flex().flex_col().gap(px(6.0));
            for (id, name) in projects {
                let on = !draft.off_projects.contains(&id);
                let toggle_id = id.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("connector-project-{id}")))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |page, _, _, cx| page.toggle_project(&toggle_id, cx)),
                        )
                        .child(widgets::toggle_switch(
                            theme,
                            on,
                            SharedString::from(format!("connector-project-switch-{id}")),
                        ))
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(if on { theme.text } else { theme.text_muted })
                                .child(SharedString::from(name)),
                        ),
                );
            }
            form = form.child(field(
                "Sessions in these projects get it",
                list.into_any_element(),
            ));
        }
        let busy = self.busy;
        form = form.child(
            div()
                .flex()
                .flex_row()
                .justify_end()
                .gap(px(6.0))
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Quiet, "Cancel")
                        .id("connector-cancel")
                        .on_click(cx.listener(|page, _, _, cx| page.close_draft(cx))),
                )
                .child(
                    widgets::text_action(
                        theme,
                        widgets::ActionTone::Filled,
                        if busy { "Saving…" } else { "Save" },
                    )
                    .id("connector-save")
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if !busy {
                            page.save(cx)
                        }
                    })),
                ),
        );
        form.into_any_element()
    }

    /// "Add a connector": the presets and a custom server.
    fn render_add(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut card = widgets::section_card(theme).mt(px(0.0));
        // A preset that is set up already is edited on its own row.
        let have: Vec<&str> = self
            .connectors()
            .iter()
            .map(|c| c.tool.name.as_str())
            .collect();
        let entries: Vec<(&'static str, &'static str, &'static str)> = connector_presets()
            .filter(|p| !have.contains(&p.id))
            .map(|p| (p.id, p.name, p.description))
            .chain(std::iter::once((
                "custom",
                "Custom MCP server",
                "Any stdio server, by its command",
            )))
            .collect();
        for (ix, (id, name, description)) in entries.into_iter().enumerate() {
            let (path, tint) = glyphs::tool(id, theme);
            let drafting = self
                .draft
                .as_ref()
                .is_some_and(|d| d.new && d.base.tool.kind == id);
            let row = widgets::card_row(theme, ix == 0)
                .child(glyphs::tile(theme, path, tint, 28.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(180.0))
                        .child(widgets::row_title(theme, name))
                        .child(widgets::meta_line(
                            theme,
                            vec![div().child(description).into_any_element()],
                        )),
                )
                .child(
                    widgets::action_button(theme, widgets::ActionTone::Quiet)
                        .id(SharedString::from(format!("connector-add-{id}")))
                        .child(if drafting { "Close" } else { "Add" })
                        .on_click(cx.listener(move |page, _, _, cx| {
                            if drafting {
                                page.close_draft(cx);
                            } else {
                                page.add(id, cx);
                            }
                        })),
                );
            let mut block = div().flex().flex_col().child(row);
            if drafting {
                block = block.child(self.render_form(theme, cx));
            }
            card = card.child(block);
        }
        widgets::section(theme, "Add a connector", card).into_any_element()
    }
}

/// A tool's command line as the form shows it. Each argument that needs it
/// is quoted with a quote character it doesn't contain, so `split_command`
/// reads it back the same.
fn command_text(tool: &AutomationTool) -> String {
    std::iter::once(tool.command.clone())
        .filter(|command| !command.is_empty())
        .chain(tool.args.iter().map(|a| {
            let plain = !a.is_empty()
                && !a.contains(char::is_whitespace)
                && !a.contains(['"', '\'']);
            if plain {
                a.clone()
            } else if !a.contains('\'') {
                format!("'{a}'")
            } else {
                format!("\"{a}\"")
            }
        }))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A custom server's form as a connector: `name` only for a new one (a saved
/// one keeps its name, and a new one may not take a name in `taken`), the
/// command line split into program and arguments (left as stored when the
/// field wasn't changed), and the token under the variable typed for it.
/// An empty token keeps the stored one.
fn custom_connector(
    mut connector: Connector,
    taken: &[String],
    name: Option<String>,
    command_line: &str,
    token_key: &str,
    token: String,
) -> Result<Connector, &'static str> {
    let command_line = command_line.trim();
    if command_line != command_text(&connector.tool) {
        let parts = split_command(command_line);
        let Some((command, args)) = parts.split_first() else {
            return Err("Enter the command that starts the server.");
        };
        connector.tool.command = command.clone();
        connector.tool.args = args.to_vec();
    }
    if let Some(name) = name {
        let name = name.trim().to_lowercase();
        if taken.contains(&name) {
            return Err(
                "A connector with that name is already set up. Choose another name, or edit that one.",
            );
        }
        connector.tool.name = name;
    }
    let key = token_key.trim();
    if key.is_empty() && !token.trim().is_empty() {
        return Err("Name the variable the token goes in, or leave the token empty.");
    }
    connector.tool.env = if key.is_empty() {
        Default::default()
    } else {
        [(key.to_string(), token)].into_iter().collect()
    };
    Ok(connector)
}

impl popover::ScrollRailHost for ConnectorsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for ConnectorsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let connectors = self.connectors().to_vec();
        let count = connectors.len();
        let message = |text: String| {
            widgets::section_card(&theme)
                .child(
                    div()
                        .p(px(16.0))
                        .text_size(crate::typography::ui_rems(12.5))
                        .line_height(crate::typography::ui_rems(18.0))
                        .text_color(theme.text_muted)
                        .child(text),
                )
                .into_any_element()
        };
        let list: AnyElement = match &self.snapshot {
            Loadable::Idle | Loadable::Loading => message("Loading…".into()),
            Loadable::Error(error) => message(error.clone()),
            Loadable::Ready(_) if connectors.is_empty() => message(
                "None yet. Add one below, and the next session you start gets its tools.".into(),
            ),
            Loadable::Ready(_) => {
                let mut card = widgets::section_card(&theme);
                for (ix, connector) in connectors.iter().enumerate() {
                    card = card.child(self.render_row(connector, ix == 0, &theme, cx));
                }
                card.into_any_element()
            }
        };
        let add = matches!(self.snapshot, Loadable::Ready(_)).then(|| self.render_add(&theme, cx));
        let scrollbar = widgets::rail(
            &mut self.scroll,
            "connectors-rail",
            &theme,
            cx,
            |page: &mut Self| &mut page.scroll,
        );
        div()
            .id("connectors-scroll-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("connectors-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(widgets::page_header(
                                    &theme,
                                    "Connectors",
                                    (count > 0).then_some(count),
                                ))
                                .child(widgets::page_subtitle(&theme, SUBTITLE))
                                .child(list)
                                .children(add),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank() -> Connector {
        Connector {
            tool: AutomationTool {
                kind: "custom".into(),
                name: "github".into(),
                command: "old".into(),
                args: Vec::new(),
                env: [("OLD_TOKEN".to_string(), String::new())]
                    .into_iter()
                    .collect(),
                ready: true,
            },
            enabled: false,
            off_projects: vec!["website".into()],
        }
    }

    #[test]
    fn a_custom_form_becomes_a_connector() {
        let made = custom_connector(
            blank(),
            &["slack".into()],
            Some(" GitHub ".into()),
            r#"npx -y "@scope/server" --flag"#,
            " GITHUB_TOKEN ",
            "ghp_x".into(),
        )
        .unwrap();
        assert_eq!(made.tool.name, "github");
        assert_eq!(made.tool.command, "npx");
        assert_eq!(made.tool.args, vec!["-y", "@scope/server", "--flag"]);
        assert_eq!(made.tool.env.len(), 1);
        assert_eq!(made.tool.env["GITHUB_TOKEN"], "ghp_x");
        // What the form doesn't show stays as it was.
        assert!(!made.enabled);
        assert_eq!(made.off_projects, vec!["website"]);
    }

    #[test]
    fn a_saved_custom_server_keeps_its_name_and_may_drop_its_token() {
        let taken = ["github".to_string()];
        let made =
            custom_connector(blank(), &taken, None, "my-server", "", String::new()).unwrap();
        assert_eq!(made.tool.name, "github");
        assert!(made.tool.env.is_empty());
        assert!(custom_connector(blank(), &taken, None, "   ", "", String::new()).is_err());
    }

    /// A new connector under a name in use would replace that one and drop
    /// its stored token: refused.
    #[test]
    fn a_new_connector_may_not_take_a_name_in_use() {
        let taken = ["github".to_string()];
        let mut new = blank();
        new.tool.command = String::new();
        new.tool.env = Default::default();
        new.tool.ready = false;
        assert!(
            custom_connector(new.clone(), &taken, Some(" GitHub".into()), "x", "", String::new())
                .is_err()
        );
        let made =
            custom_connector(new, &taken, Some("gh".into()), "x", "", String::new()).unwrap();
        assert_eq!(made.tool.name, "gh");
    }

    /// A typed token with no variable to put it in would be dropped while
    /// the connector shows as ready: refused.
    #[test]
    fn a_token_needs_a_variable() {
        assert!(custom_connector(blank(), &[], None, "my-server", " ", "ghp_x".into()).is_err());
    }

    /// Opening a saved server and saving it again leaves its arguments as
    /// they were, quotes inside them included.
    #[test]
    fn an_unchanged_command_keeps_its_arguments() {
        let mut saved = blank();
        saved.tool.command = "sh".into();
        saved.tool.args = vec![
            "-c".into(),
            r#"node "my server.js""#.into(),
            r#"--json='{"a":1}'"#.into(),
            String::new(),
        ];
        let shown = command_text(&saved.tool);
        let made = custom_connector(saved.clone(), &[], None, &shown, "OLD_TOKEN", String::new())
            .unwrap();
        assert_eq!(made.tool.args, saved.tool.args);
        // Arguments with one kind of quote read back the same once typed.
        saved.tool.args = vec!["-c".into(), r#"node "my server.js""#.into(), String::new()];
        let reread = split_command(&command_text(&saved.tool));
        assert_eq!(reread[0], "sh");
        assert_eq!(reread[1..], saved.tool.args[..]);
    }
}
