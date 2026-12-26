//! Settings → Skills (IM37, `halterio_engine::skills_manager`): install a
//! skill once for every agent on a computer.
//!
//! The page lists every skill the agents see outside a project, with the
//! agents that see each and where it lives. A skill installs from a folder
//! or a Git address into that computer's `~/.agents/skills`, which every
//! agent reads, after the person has read its `SKILL.md`. Skills this page
//! installed can be fetched again (Update) or removed; any other skill is
//! read-only, with Show in folder on this computer.
//!
//! Another computer is reached the way the terminal shell card reaches one;
//! the engine refuses changes over the account relay, so they need Direct
//! Link.

use gpui::{
    AnyElement, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use halterio_engine::skills_manager::{
    AGENTS, GlobalSkill, PreviewStatus, SkillPreview, SkillSource, SkillsSnapshot,
};
use halterio_rpc::methods;
use serde_json::json;

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::icons::{self, icon};
use crate::popover::{self, Loadable};
use crate::settings::widgets::{self, ActionTone};
use crate::state::AppState;
use crate::theme::Theme;

/// A computer the page can address.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Computer {
    id: String,
    name: String,
    local: bool,
}

/// This computer first, then the others in the order they were added.
/// Phones and Cloud computers aren't offered: a phone has no agents, and a
/// Cloud computer is reached over the relay, which refuses installs.
fn computers(state: &AppState) -> Vec<Computer> {
    let local_id = state.local_device_id.clone();
    let mut devices: Vec<_> = state
        .devices
        .iter()
        .filter(|device| matches!(device.platform.as_str(), "macos" | "windows" | "linux"))
        .filter(|device| !device.id.starts_with(halterio_proto::CLOUD_DEVICE_PREFIX))
        .collect();
    devices.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
    let mut found: Vec<Computer> = devices
        .into_iter()
        .map(|device| Computer {
            id: device.id.clone(),
            name: device.name.clone(),
            local: local_id.as_deref() == Some(device.id.as_str()),
        })
        .collect();
    if !found.iter().any(|computer| computer.local) {
        found.push(Computer {
            id: local_id.unwrap_or_default(),
            name: "This computer".into(),
            local: true,
        });
    }
    found.sort_by_key(|computer| !computer.local);
    found
}

/// A fetched skill waiting for the person: Install, or Update of `update`.
struct Pending {
    source: SkillSource,
    preview: SkillPreview,
    update: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Busy {
    Fetching,
    Installing,
    Removing(String),
}

pub struct SkillsPage {
    state: Entity<AppState>,
    computer: Computer,
    computer_select: widgets::SelectState,
    snapshot: Loadable<SkillsSnapshot>,
    source: Entity<ComposerInput>,
    subfolder: Entity<ComposerInput>,
    pending: Option<Pending>,
    busy: Option<Busy>,
    remove_confirm: Option<String>,
    error: Option<String>,
    scroll: widgets::PageScroll,
    task: Option<Task<()>>,
    /// A fixture: no engine, nothing loads.
    fixture: bool,
    _observe: Vec<Subscription>,
}

impl SkillsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let source = cx.new(|cx| {
            ComposerInput::new("A folder, like ~/skills/review, or a Git address", cx)
                .with_single_line()
        });
        let subfolder =
            cx.new(|cx| ComposerInput::new("Subfolder (optional)", cx).with_single_line());
        let on_event = |page: &mut Self,
                        _: Entity<ComposerInput>,
                        event: &ComposerInputEvent,
                        cx: &mut Context<Self>| match event {
            ComposerInputEvent::Submitted | ComposerInputEvent::ModifiedSubmitted => {
                page.look(cx)
            }
            ComposerInputEvent::Edited => {
                if page.error.take().is_some() {
                    cx.notify();
                }
            }
            _ => {}
        };
        let observe = vec![
            cx.subscribe(&source, on_event),
            cx.subscribe(&subfolder, on_event),
            cx.observe(&state, |page, _, cx| page.follow_computers(cx)),
        ];
        let computer = computers(state.read(cx)).remove(0);
        let mut page = Self {
            state,
            computer,
            computer_select: widgets::SelectState::default(),
            snapshot: Loadable::Idle,
            source,
            subfolder,
            pending: None,
            busy: None,
            remove_confirm: None,
            error: None,
            scroll: widgets::PageScroll::default(),
            task: None,
            fixture: false,
            _observe: observe,
        };
        page.load(cx);
        page
    }

    /// Fixtures: show `snapshot`, and `pending` as a fetched skill typed in
    /// as `typed`.
    #[doc(hidden)]
    pub fn fixture_show(
        &mut self,
        snapshot: SkillsSnapshot,
        pending: Option<(SkillSource, SkillPreview)>,
        typed: &str,
        cx: &mut Context<Self>,
    ) {
        self.fixture = true;
        self.task = None;
        self.busy = None;
        self.error = None;
        self.snapshot = Loadable::Ready(snapshot);
        self.pending = pending.map(|(source, preview)| Pending {
            update: (preview.status == PreviewStatus::Update).then(|| preview.name.clone()),
            source,
            preview,
        });
        let subfolder = match self.pending.as_ref().map(|pending| &pending.source) {
            Some(SkillSource::Git {
                subfolder: Some(subfolder),
                ..
            }) => subfolder.clone(),
            _ => String::new(),
        };
        self.source.update(cx, |input, cx| input.set_text(typed, cx));
        self.subfolder
            .update(cx, |input, cx| input.set_text(subfolder, cx));
        cx.notify();
    }

    /// Fixtures: the confirm step of Remove on `name`, or an error.
    #[doc(hidden)]
    pub fn fixture_state(
        &mut self,
        remove_confirm: Option<&str>,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.remove_confirm = remove_confirm.map(str::to_owned);
        self.error = error.map(str::to_owned);
        cx.notify();
    }

    /// Keep the shown computer while it is known; else this one.
    fn follow_computers(&mut self, cx: &mut Context<Self>) {
        let known = computers(self.state.read(cx));
        if known.iter().any(|computer| computer.id == self.computer.id) {
            return;
        }
        self.computer = known[0].clone();
        self.load(cx);
    }

    fn params(&self, mut params: serde_json::Value) -> serde_json::Value {
        // This computer's engine answers directly.
        params["targetDeviceId"] =
            json!((!self.computer.local).then_some(self.computer.id.clone()));
        params
    }

    /// Call the shown computer; `done` gets the reply on the page.
    fn call(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        action: &'static str,
        done: impl FnOnce(&mut Self, serde_json::Value, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.fixture {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.error = Some(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            self.busy = None;
            cx.notify();
            return;
        };
        let params = self.params(params);
        self.error = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            this.update(cx, |page, cx| {
                page.busy = None;
                match result {
                    Ok(value) => done(page, value, cx),
                    Err(error) => {
                        let message = crate::user_error::rpc(action, &error);
                        if method == methods::LIST_GLOBAL_SKILLS {
                            page.snapshot = Loadable::Error(message);
                        } else {
                            page.error = Some(message);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.snapshot = Loadable::Loading;
        self.pending = None;
        self.remove_confirm = None;
        self.call(
            methods::LIST_GLOBAL_SKILLS,
            json!({}),
            "load the skills",
            |page, value, _| page.take_snapshot(value),
            cx,
        );
    }

    fn take_snapshot(&mut self, value: serde_json::Value) {
        self.snapshot = match serde_json::from_value::<SkillsSnapshot>(value) {
            Ok(snapshot) => Loadable::Ready(snapshot),
            Err(error) => Loadable::Error(crate::user_error::describe("load the skills", error)),
        };
    }

    /// Fetch what the person typed and show its `SKILL.md`.
    fn look(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let typed = self.source.read(cx).text().trim().to_owned();
        if typed.is_empty() {
            self.error = Some("Type a folder or a Git address first.".into());
            cx.notify();
            return;
        }
        let source = SkillSource::from_input(&typed, self.subfolder.read(cx).text());
        self.fetch(source, None, cx);
    }

    fn fetch(&mut self, source: SkillSource, update: Option<String>, cx: &mut Context<Self>) {
        self.busy = Some(Busy::Fetching);
        self.pending = None;
        self.remove_confirm = None;
        let params = json!({ "source": source });
        self.call(
            methods::PREVIEW_SKILL,
            params,
            "fetch the skill",
            move |page, value, _| match serde_json::from_value::<SkillPreview>(value) {
                Ok(preview) => {
                    page.pending = Some(Pending {
                        source,
                        preview,
                        update,
                    })
                }
                Err(error) => {
                    page.error = Some(crate::user_error::describe("fetch the skill", error))
                }
            },
            cx,
        );
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        if self.busy.is_some() {
            return;
        }
        let commit = pending.preview.commit.clone();
        // A row's Update names its folder; a typed source whose name this
        // page installed before updates that one.
        let update = pending.update.clone().or_else(|| {
            (pending.preview.status == PreviewStatus::Update).then(|| pending.preview.name.clone())
        });
        let (method, params, action) = match update {
            Some(name) => (
                methods::UPDATE_SKILL,
                // The engine refuses an update from another source than
                // the one previewed here.
                json!({ "name": name, "source": pending.source, "expectedCommit": commit }),
                "update the skill",
            ),
            None => (
                methods::INSTALL_SKILL,
                json!({ "source": pending.source, "expectedCommit": commit }),
                "install the skill",
            ),
        };
        self.busy = Some(Busy::Installing);
        self.call(
            method,
            params,
            action,
            |page, value, cx| {
                page.pending = None;
                page.source.update(cx, |input, cx| input.set_text("", cx));
                page.subfolder.update(cx, |input, cx| input.set_text("", cx));
                page.take_snapshot(value);
            },
            cx,
        );
    }

    fn remove(&mut self, name: String, cx: &mut Context<Self>) {
        self.remove_confirm = None;
        self.busy = Some(Busy::Removing(name.clone()));
        self.call(
            methods::REMOVE_SKILL,
            json!({ "name": name }),
            "remove the skill",
            |page, value, _| page.take_snapshot(value),
            cx,
        );
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    /// `~/…` for a path in the shown computer's home folder.
    fn tilde(&self, path: &str) -> String {
        let Some(snapshot) = self.snapshot.ready() else {
            return path.to_owned();
        };
        let home = std::path::Path::new(&snapshot.install_root)
            .parent()
            .and_then(std::path::Path::parent);
        match home.and_then(|home| std::path::Path::new(path).strip_prefix(home).ok()) {
            Some(rest) if !rest.as_os_str().is_empty() => {
                format!("~/{}", rest.to_string_lossy().replace('\\', "/"))
            }
            _ => path.to_owned(),
        }
    }

    fn render_computer_switcher(
        &self,
        known: Vec<Computer>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = theme.text_muted;
        let selected = known
            .iter()
            .position(|computer| computer.id == self.computer.id)
            .unwrap_or(0);
        let options = known.iter().map(|computer| {
            let option = widgets::SelectOption::new(computer.name.clone()).leading(move || {
                icon(icons::MONITOR)
                    .size(px(16.0))
                    .flex_none()
                    .text_color(muted)
                    .into_any_element()
            });
            if computer.local {
                option.detail("You")
            } else {
                option
            }
        });
        widgets::select("skills-computer", "Computer", theme, |page: &mut Self| {
            &mut page.computer_select
        })
        .options(options.collect::<Vec<_>>(), selected)
        .menu_width(260.0)
        .heading("Computers")
        .on_select(move |page, ix, _, cx| {
            if let Some(computer) = known.get(ix).cloned()
                && computer.id != page.computer.id
            {
                page.computer = computer;
                page.load(cx);
            }
        })
        .render(&self.computer_select, cx)
        .into_any_element()
    }

    fn render_install(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let fetching = self.busy == Some(Busy::Fetching);
        let inputs = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(240.0))
                    .child(popover::dialog_field(self.source.clone().into_any_element())),
            )
            .child(
                div()
                    .w(px(180.0))
                    .flex_none()
                    .child(popover::dialog_field(self.subfolder.clone().into_any_element())),
            )
            .child(
                widgets::action_button(theme, ActionTone::Filled)
                    .id("skills-look")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .when(fetching, |button| button.opacity(0.5))
                    .child(if fetching { "Fetching…" } else { "Look at it" })
                    .on_click(cx.listener(|page, _, _, cx| page.look(cx))),
            );
        let mut card = widgets::section_card(theme).mt_0().child(
            div()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(inputs)
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .line_height(crate::typography::ui_rems(16.0))
                        .text_color(theme.text_muted)
                        .child(
                            "A folder that holds a SKILL.md, or a Git repository (https://, ssh:// \
                             or git@host:path) with the skill’s folder inside it. You read its \
                             SKILL.md before anything is installed.",
                        ),
                ),
        );
        if let Some(pending) = &self.pending {
            card = card.child(self.render_pending(pending, theme, cx));
        }
        if let Some(error) = &self.error {
            card = card.child(
                div()
                    .px(px(16.0))
                    .pb(px(16.0))
                    .child(widgets::error_strip(theme, error.clone())),
            );
        }
        widgets::section(theme, "Install a skill", card).into_any_element()
    }

    fn render_pending(&self, pending: &Pending, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let preview = &pending.preview;
        let installing = self.busy == Some(Busy::Installing);
        let (badge, can_install, verb) = match (preview.status, &pending.update) {
            (PreviewStatus::UpToDate, _) => (Some("Up to date"), false, "Install"),
            (PreviewStatus::Taken, _) => (Some("Name taken"), false, "Install"),
            (PreviewStatus::OtherSource, _) => (Some("Installed"), false, "Install"),
            (PreviewStatus::Update, _) | (_, Some(_)) => (Some("Update"), true, "Update"),
            (PreviewStatus::New, None) => (None, true, "Install"),
        };
        let mut meta = vec![
            format!("{} file{}", preview.files, if preview.files == 1 { "" } else { "s" }),
            format_size(preview.bytes),
        ];
        if let Some(commit) = &preview.commit {
            meta.push(format!("commit {}", &commit[..commit.len().min(7)]));
        }
        meta.push(pending.source.label());
        let note = match preview.status {
            PreviewStatus::Taken => Some(format!(
                "Another skill already uses the folder “{}” in ~/.agents/skills. Halterio won’t \
                 replace a skill it didn’t install.",
                preview.name
            )),
            PreviewStatus::UpToDate => {
                Some("This commit is installed already.".to_string())
            }
            PreviewStatus::OtherSource => Some(format!(
                "Halterio installed “{}” from somewhere else. Remove it first to install this one.",
                preview.name
            )),
            _ if preview.skipped > 0 => Some(format!(
                "{} link{} or special file{} won’t be copied.",
                preview.skipped,
                if preview.skipped == 1 { "" } else { "s" },
                if preview.skipped == 1 { "" } else { "s" },
            )),
            _ => None,
        };
        let scripts = (!preview.scripts.is_empty()).then(|| {
            let shown: Vec<&str> = preview.scripts.iter().take(4).map(String::as_str).collect();
            let more = preview.scripts.len().saturating_sub(shown.len());
            format!(
                "It has files an agent could run: {}{}. Halterio doesn’t run them; an agent may \
                 when it uses the skill.",
                shown.join(", "),
                if more > 0 { format!(" and {more} more") } else { String::new() }
            )
        });
        let text = if preview.truncated {
            format!("{}\n…", preview.text.trim_end())
        } else {
            preview.text.trim_end().to_owned()
        };
        let actions = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                widgets::text_action(theme, ActionTone::Quiet, "Cancel")
                    .id("skills-cancel")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.pending = None;
                        cx.notify();
                    })),
            )
            .when(can_install, |row| {
                row.child(
                    widgets::text_action(
                        theme,
                        ActionTone::Solid,
                        if installing { "Installing…" } else { verb },
                    )
                    .id("skills-install")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .on_click(cx.listener(|page, _, _, cx| page.confirm(cx))),
                )
            });
        let line = |text: String, color: gpui::Hsla| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(crate::typography::ui_rems(16.0))
                .text_color(color)
                .child(SharedString::from(text))
        };
        div()
            .mx(px(16.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(widgets::row_divider(theme))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(SharedString::from(preview.name.clone())),
                    )
                    .when_some(badge, |row, badge| row.child(widgets::badge(theme, badge)))
                    .child(div().flex_1())
                    .child(actions),
            )
            .when(!preview.description.is_empty(), |column| {
                column.child(line(preview.description.clone(), theme.text_muted))
            })
            .child(widgets::meta_line(
                theme,
                meta.into_iter()
                    .map(|fragment| div().truncate().child(fragment).into_any_element())
                    .collect(),
            ))
            .when_some(note, |column, note| column.child(line(note, theme.text_muted)))
            .when_some(scripts, |column, scripts| {
                column.child(widgets::warning_strip(theme, scripts))
            })
            .child(
                div()
                    .id("skills-preview-text")
                    .max_h(px(260.0))
                    .overflow_y_scroll()
                    .rounded(px(8.0))
                    .bg(theme.wash(0.05))
                    .p(px(12.0))
                    .font_family(theme.font_mono.clone())
                    .text_size(crate::typography::ui_rems(12.0))
                    .line_height(crate::typography::ui_rems(17.0))
                    .text_color(theme.text)
                    .child(SharedString::from(text)),
            )
            .into_any_element()
    }

    fn render_skill(
        &self,
        skill: &GlobalSkill,
        first: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let agents = if AGENTS.iter().all(|agent| skill.agents.contains(agent)) {
            "Every agent".to_string()
        } else {
            skill
                .agents
                .iter()
                .map(|agent| crate::automations::harness_label(*agent))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut meta = vec![
            div().child(SharedString::from(agents)).into_any_element(),
            div()
                .truncate()
                .child(SharedString::from(self.tilde(&skill.dir)))
                .into_any_element(),
        ];
        let line = |text: String, color: gpui::Hsla| {
            div()
                .mt(px(4.0))
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(crate::typography::ui_rems(16.0))
                .text_color(color)
                .child(SharedString::from(text))
        };
        let name = skill.name.clone();
        let removing = self.busy == Some(Busy::Removing(name.clone()));
        let confirming = self.remove_confirm.as_deref() == Some(name.as_str());
        let mut actions = div().flex().flex_row().items_center().gap(px(4.0)).flex_none();
        let folder_name = std::path::Path::new(&skill.dir)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.clone());
        if let Some(managed) = &skill.managed {
            meta.push(
                div()
                    .truncate()
                    .child(SharedString::from(format!("From {}", managed.source.label())))
                    .into_any_element(),
            );
            let source = managed.source.clone();
            let update_name = folder_name.clone();
            actions = actions.child(
                widgets::action_button(theme, ActionTone::Quiet)
                    .id(SharedString::from(format!("skills-update-{name}")))
                    .child("Update")
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if page.busy.is_none() {
                            page.fetch(source.clone(), Some(update_name.clone()), cx);
                        }
                    })),
            );
            let remove_name = folder_name.clone();
            actions = actions.child(
                widgets::action_button(
                    theme,
                    if confirming {
                        ActionTone::Danger
                    } else {
                        ActionTone::QuietDanger
                    },
                )
                .id(SharedString::from(format!("skills-remove-{name}")))
                .when(removing, |button| button.opacity(0.5))
                .child(if removing {
                    "Removing…"
                } else if confirming {
                    "Remove for good"
                } else {
                    "Remove"
                })
                .on_click(cx.listener(move |page, _, _, cx| {
                    if page.busy.is_some() {
                        return;
                    }
                    if page.remove_confirm.as_deref() == Some(remove_name.as_str()) {
                        page.remove(remove_name.clone(), cx);
                    } else {
                        page.remove_confirm = Some(remove_name.clone());
                        cx.notify();
                    }
                })),
            );
        } else if self.computer.local {
            let dir = std::path::PathBuf::from(&skill.dir);
            actions = actions.child(
                widgets::action_button(theme, ActionTone::Quiet)
                    .id(SharedString::from(format!("skills-reveal-{name}-{}", skill.dir)))
                    .child("Show in folder")
                    .on_click(move |_, _, cx| cx.reveal_path(&dir)),
            );
        }
        widgets::card_row(theme, first)
            .items_start()
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(widgets::row_title(theme, skill.name.clone()))
                            .when(skill.managed.is_some(), |row| {
                                row.child(widgets::badge(theme, "Installed here"))
                            }),
                    )
                    .when(!skill.description.is_empty(), |column| {
                        column.child(line(skill.description.clone(), theme.text_muted))
                    })
                    .child(div().mt(px(2.0)).child(widgets::meta_line(theme, meta))),
            )
            .child(actions)
            .into_any_element()
    }

    fn render_list(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let empty = |text: String| {
            widgets::section_card(theme)
                .mt_0()
                .child(
                    div()
                        .p(px(16.0))
                        .text_size(crate::typography::ui_rems(12.5))
                        .line_height(crate::typography::ui_rems(18.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(text)),
                )
                .into_any_element()
        };
        let body = match &self.snapshot {
            Loadable::Ready(snapshot) if snapshot.skills.is_empty() => empty(
                "No skills yet. Install one above, or ask an agent to write one into \
                 ~/.agents/skills."
                    .into(),
            ),
            Loadable::Ready(snapshot) => {
                let mut card = widgets::section_card(theme).mt_0();
                for (ix, skill) in snapshot.skills.iter().enumerate() {
                    card = card.child(self.render_skill(skill, ix == 0, theme, cx));
                }
                card.into_any_element()
            }
            Loadable::Error(error) => widgets::section_card(theme)
                .mt_0()
                .child(
                    div()
                        .p(px(16.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(widgets::error_strip(theme, error.clone()))
                        .child(
                            widgets::text_action(theme, ActionTone::Quiet, "Retry")
                                .id("skills-retry")
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .on_click(cx.listener(|page, _, _, cx| page.load(cx))),
                        ),
                )
                .into_any_element(),
            _ => empty("Loading…".into()),
        };
        widgets::section(theme, "Installed skills", body).into_any_element()
    }
}

fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} bytes")
    } else if bytes < 1024 * 1024 {
        format!("{:.0} KB", (bytes as f64 / 1024.0).ceil())
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

impl popover::ScrollRailHost for SkillsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for SkillsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let count = self.snapshot.ready().map(|s| s.skills.len()).unwrap_or(0);
        let known = computers(self.state.read(cx));
        let switcher = (known.len() > 1)
            .then(|| self.render_computer_switcher(known, &theme, cx));
        let install = self.render_install(&theme, cx);
        let list = self.render_list(&theme, cx);
        let scrollbar = widgets::rail(&mut self.scroll, "skills-rail", &theme, cx, |page: &mut Self| {
            &mut page.scroll
        });
        div()
            .id("skills-scroll-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("skills-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(widgets::page_header(
                                    &theme,
                                    "Skills",
                                    (count > 0).then_some(count),
                                ))
                                .child(widgets::page_subtitle(
                                    &theme,
                                    "A skill installed here is read by every agent on the \
                                     computer: it goes in ~/.agents/skills. Nothing in a skill \
                                     runs while it’s installed.",
                                ))
                                .when_some(switcher, |column, switcher| {
                                    column.child(div().mt(px(16.0)).flex().child(switcher))
                                })
                                .child(install)
                                .child(list),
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

    fn device(id: &str, platform: &str, minutes: i64) -> halterio_proto::Device {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": id.to_uppercase(),
            "platform": platform,
            "lastSeenAt": null,
            "createdAt": chrono::Utc::now() - chrono::TimeDelta::minutes(minutes),
        }))
        .unwrap()
    }

    #[test]
    fn computers_put_this_one_first_and_leave_out_phones() {
        let mut state = AppState::new();
        assert_eq!(computers(&state).len(), 1, "this computer, before its row syncs");
        assert!(computers(&state)[0].local);
        state.local_device_id = Some("mac".into());
        state.devices = vec![
            device("old-pc", "windows", 50),
            device("phone", "ios", 40),
            device("mac", "macos", 30),
            device("box", "linux", 10),
        ];
        let ids: Vec<String> = computers(&state).into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["mac", "old-pc", "box"]);
    }

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(format_size(12), "12 bytes");
        assert_eq!(format_size(1500), "2 KB");
        assert_eq!(format_size(3 * 1024 * 1024 + 1), "3.0 MB");
    }
}
