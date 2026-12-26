//! New project → a folder → New project here… (T17): a fresh folder with
//! its own git repository in the folder being browsed, on the computer the
//! picker is on, and, when ticked, a GitHub repository made there with
//! `gh` (private unless "Make it public" is ticked too).
//!
//! The form asks the computer `GithubCliStatus` when it opens: the box is
//! off, with the reason, when `gh` is missing or signed out there, or when
//! the computer is reached through the account relay (which never makes a
//! GitHub repository). An engine that doesn't know `GithubCliStatus`
//! doesn't know `CreateRepo {parent}` either, so the form waits for that
//! answer and asks for the update instead of making the folder elsewhere.
//! Not for Cloud: a Cloud project is a repository, picked in its own step.

use gpui::{Context, Entity, SharedString, Subscription, Task, Window};
use halterio_proto::Device;
use halterio_proto::new_project::{
    CreatedRepo, GITHUB_OVER_RELAY_REFUSAL, GithubCliStatus, NewProjectGithub, folder_name,
};
use halterio_rpc::{RpcError, methods};

use super::*;

/// A 16px checkbox in the theme's accent.
fn checkbox(theme: &Theme, on: bool) -> gpui::Div {
    div()
        .flex_none()
        .size(px(16.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .when(on, |el| el.bg(theme.accent))
        .when(!on, |el| {
            el.border_1().border_color(theme.text_muted.opacity(0.5))
        })
        .when(on, |el| {
            el.child(icon(icons::CHECK).size(px(12.0)).text_color(gpui::white()))
        })
}

/// What the form knows about `gh` on the computer.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum GhCheck {
    Checking,
    Known(GithubCliStatus),
    /// Can't be asked (the relay, an error): the box stays off with this.
    Unavailable(SharedString),
    /// The computer's Halterio predates New project here.
    Outdated,
}

pub(super) struct ScratchForm {
    pub(super) device: Device,
    /// The folder the new one goes in (the picker's open folder).
    pub(super) parent: String,
    /// `targetDeviceId` for the calls (`None` on this computer).
    target: Option<String>,
    name: Entity<ComposerInput>,
    pub(super) github: bool,
    pub(super) public: bool,
    pub(super) check: GhCheck,
    pub(super) busy: bool,
    pub(super) error: Option<SharedString>,
    focus_pending: bool,
    _check: Option<Task<()>>,
    _submit: Option<Task<()>>,
    _events: Subscription,
}

impl ScratchForm {
    /// The folder name the typed name becomes.
    pub(super) fn folder(&self, cx: &App) -> Option<String> {
        folder_name(self.name.read(cx).text())
    }

    fn github_reason(&self) -> Option<SharedString> {
        match &self.check {
            GhCheck::Checking => None,
            GhCheck::Known(status) => {
                // The form is often about another computer: name it.
                let computer = match self.target {
                    None => "this computer",
                    Some(_) => self.device.name.as_str(),
                };
                status.unavailable_reason(computer).map(SharedString::from)
            }
            GhCheck::Unavailable(reason) => Some(reason.clone()),
            GhCheck::Outdated => None,
        }
    }

    fn github_ready(&self) -> bool {
        matches!(self.check, GhCheck::Known(GithubCliStatus::Ready { .. }))
    }

    /// Whether Create does anything now.
    pub(super) fn can_create(&self, cx: &App) -> bool {
        !self.busy
            && self.folder(cx).is_some()
            && !matches!(self.check, GhCheck::Checking | GhCheck::Outdated)
    }
}

/// The text a `GithubCliStatus` failure leaves on the form.
pub(super) fn check_failure(device: &str, err: &RpcError) -> GhCheck {
    match err {
        RpcError::UnknownMethod(_) => GhCheck::Outdated,
        _ if crate::user_error::classify_rpc(err) == crate::user_error::Cause::Outdated => {
            GhCheck::Outdated
        }
        RpcError::Failed(message) | RpcError::Transport(message)
            if message.contains(GITHUB_OVER_RELAY_REFUSAL) =>
        {
            GhCheck::Unavailable(GITHUB_OVER_RELAY_REFUSAL.into())
        }
        _ => GhCheck::Unavailable(
            crate::user_error::rpc(&format!("check GitHub on {device}"), err).into(),
        ),
    }
}

/// `owner/name` of a GitHub URL, for the toast.
fn github_label(url: &str) -> String {
    url.trim()
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .strip_prefix("https://github.com/")
        .unwrap_or(url)
        .to_owned()
}

impl Shell {
    /// Open the form over the picker, for `parent` on `device`.
    pub(super) fn open_new_project_scratch(
        &mut self,
        device: Device,
        parent: String,
        name: String,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| ComposerInput::new("Project name", cx));
        input.update(cx, |input, cx| input.set_text(name, cx));
        let events = cx.subscribe(&input, |this: &mut Shell, _, event, cx| match event {
            ComposerInputEvent::Submitted | ComposerInputEvent::ModifiedSubmitted => {
                this.submit_new_project_scratch(cx)
            }
            ComposerInputEvent::Edited => {
                if let Some(form) = this.new_project_scratch_mut() {
                    form.error = None;
                }
                cx.notify();
            }
            _ => {}
        });
        let check_task = self.state.read(cx).engine().cloned().map(|engine| {
            let mut params = serde_json::Map::new();
            if let Some(target) = &target {
                params.insert("targetDeviceId".into(), target.clone().into());
            }
            let device_name = device.name.clone();
            cx.spawn(async move |this, cx| {
                let result = engine
                    .client()
                    .call_as::<GithubCliStatus>(methods::GITHUB_CLI_STATUS, params.into())
                    .await;
                this.update(cx, |shell, cx| {
                    if let Some(form) = shell.new_project_scratch_mut() {
                        form.check = match result {
                            Ok(status) => GhCheck::Known(status),
                            Err(err) => check_failure(&device_name, &err),
                        };
                        if !form.github_ready() {
                            form.github = false;
                            form.public = false;
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
        });
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.scratch = Some(ScratchForm {
            device,
            parent,
            target,
            name: input,
            github: false,
            public: false,
            check: GhCheck::Checking,
            busy: false,
            error: None,
            focus_pending: true,
            _check: check_task,
            _submit: None,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn new_project_scratch_mut(&mut self) -> Option<&mut ScratchForm> {
        self.add_space.as_mut()?.scratch.as_mut()
    }

    /// Back to the folder list, from Back or Esc. Ignored while Creating…:
    /// closing would drop the task holding the reply, so the new folder
    /// would never become a project and a GitHub result would go unseen.
    pub(super) fn back_from_new_project_scratch(&mut self, cx: &mut Context<Self>) {
        if self.new_project_scratch_mut().is_some_and(|form| form.busy) {
            return;
        }
        self.close_new_project_scratch(cx);
    }

    /// Close the form (also when its CreateRepo reply arrives).
    pub(super) fn close_new_project_scratch(&mut self, cx: &mut Context<Self>) {
        if let Some(flow) = self.add_space.as_mut() {
            flow.scratch = None;
            flow.focus_pending = true;
        }
        cx.notify();
    }

    pub(super) fn toggle_new_project_github(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.new_project_scratch_mut()
            && !form.busy
            && form.github_ready()
        {
            form.github = !form.github;
            if !form.github {
                form.public = false;
            }
            cx.notify();
        }
    }

    pub(super) fn toggle_new_project_public(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.new_project_scratch_mut()
            && !form.busy
            && form.github
        {
            form.public = !form.public;
            cx.notify();
        }
    }

    /// `CreateRepo` on the form's computer, then the folder becomes the
    /// project, as a clone does.
    pub(super) fn submit_new_project_scratch(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let Some(form) = self.add_space.as_ref().and_then(|flow| flow.scratch.as_ref()) else {
            return;
        };
        if !form.can_create(cx) {
            if form.folder(cx).is_none() && !form.name.read(cx).text().trim().is_empty() {
                let message = "Use letters, numbers, dots, dashes or underscores for the name.";
                if let Some(form) = self.new_project_scratch_mut() {
                    form.error = Some(message.into());
                }
                cx.notify();
            }
            return;
        }
        let name = form.name.read(cx).text().trim().to_owned();
        let device = form.device.clone();
        let mut params = serde_json::Map::new();
        params.insert("name".into(), name.into());
        params.insert("parent".into(), form.parent.clone().into());
        let github = form.github.then_some(NewProjectGithub {
            private: !form.public,
        });
        if let Some(github) = github
            && let Ok(value) = serde_json::to_value(github)
        {
            params.insert("github".into(), value);
        }
        if let Some(target) = &form.target {
            params.insert("targetDeviceId".into(), target.clone().into());
        }
        let task = cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<CreatedRepo>(methods::CREATE_REPO, params.into())
                .await;
            this.update(cx, |shell, cx| {
                match result {
                    Ok(created) => {
                        // The palette under the form shows "Adding…" and
                        // any failure to add the folder as a project.
                        shell.close_new_project_scratch(cx);
                        match created.github {
                            Some(outcome) => match (outcome.url, outcome.error) {
                                (_, Some(error)) => crate::toast::error(
                                    cx,
                                    crate::user_error::describe(
                                        "create the GitHub repository",
                                        error,
                                    ),
                                ),
                                (Some(url), None) => crate::toast::success(
                                    cx,
                                    format!("Created {} on GitHub.", github_label(&url)),
                                ),
                                (None, None) => {
                                    crate::toast::success(cx, "Created the GitHub repository.")
                                }
                            },
                            None => {}
                        }
                        shell.add_space_create(engine, device, created.repo.path, true, cx);
                    }
                    Err(err) => {
                        if let Some(form) = shell.new_project_scratch_mut() {
                            form.busy = false;
                            form.error =
                                Some(crate::user_error::rpc("create the project", &err).into());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(form) = self.new_project_scratch_mut() {
            form.busy = true;
            form.error = None;
            form._submit = Some(task);
        }
        cx.notify();
    }

    /// The form, drawn in place of the picker while it is open.
    pub(super) fn render_new_project_scratch(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let form = self.add_space.as_mut()?.scratch.as_mut()?;
        if std::mem::take(&mut form.focus_pending) {
            window.focus(&form.name.focus_handle(cx), cx);
        }
        let input = form.name.clone();
        let device = form.device.name.clone();
        let parent = form.parent.clone();
        let github = form.github;
        let public = form.public;
        let busy = form.busy;
        let ready = form.github_ready();
        let reason = form.github_reason();
        let check = form.check.clone();
        let error = form.error.clone();
        let folder = form.folder(cx);
        let can_create = form.can_create(cx);
        let typed = !form.name.read(cx).text().trim().is_empty();

        let muted = |text: SharedString| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(px(17.0))
                .text_color(theme.text_muted)
                .child(text)
        };
        let target_line = match &folder {
            Some(folder) => format!("Creates {}", crate::pickers::child_path(&parent, folder)),
            None if typed => "Use letters, numbers, dots, dashes or underscores.".to_string(),
            None => format!("In {parent}"),
        };
        let github_line: SharedString = match (&check, &reason) {
            (GhCheck::Checking, _) => format!("Checking GitHub on {device}…").into(),
            (GhCheck::Outdated, _) => {
                format!("Halterio on {device} needs an update to create a project here.").into()
            }
            (_, Some(reason)) => reason.clone(),
            (GhCheck::Known(GithubCliStatus::Ready { login: Some(login) }), None) => {
                format!("With the GitHub CLI on {device}, as {login}.").into()
            }
            _ => format!("With the GitHub CLI on {device}.").into(),
        };
        let choice = |id: &'static str, on: bool, enabled: bool, title: &'static str, detail: SharedString| {
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_start()
                .gap(px(10.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .role(gpui::Role::CheckBox)
                .aria_label(SharedString::from(title))
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(crate::theme::card_selected_bg()))
                })
                .when(!enabled, |el| el.opacity(0.55))
                .child(div().mt(px(1.0)).child(checkbox(&theme, on)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(theme.text)
                                .child(title),
                        )
                        .child(muted(detail)),
                )
        };
        let github_row = choice(
            "new-project-github",
            github,
            ready && !busy,
            "Create a GitHub repository",
            github_line,
        )
        .when(ready && !busy, |el| {
            el.on_click(cx.listener(|this, _, _, cx| this.toggle_new_project_github(cx)))
        });
        let public_row = github.then(|| {
            choice(
                "new-project-public",
                public,
                !busy,
                "Make it public",
                "Anyone can see a public repository. Leave this off to keep it private.".into(),
            )
            .ml(px(26.0))
            .when(!busy, |el| {
                el.on_click(cx.listener(|this, _, _, cx| this.toggle_new_project_public(cx)))
            })
        });
        let create_label = match (busy, github) {
            (true, _) => "Creating…",
            (false, true) if public => "Create with public repository",
            (false, true) => "Create with private repository",
            (false, false) => "Create project",
        };
        let card = popover::dialog_card(&theme)
            .w(px(440.0))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    this.back_from_new_project_scratch(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "New project"))
            .child(div().mt(px(4.0)).child(muted(
                format!("A new folder with its own git repository on {device}.").into(),
            )))
            .child(
                div()
                    .mt(px(14.0))
                    .child(popover::dialog_field(input.into_any_element())),
            )
            .child(
                div()
                    .mt(px(6.0))
                    .px(px(2.0))
                    .truncate()
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(if folder.is_none() && typed {
                        theme.danger
                    } else {
                        theme.text_muted
                    })
                    .child(target_line),
            )
            .child(
                div()
                    .mt(px(12.0))
                    .mx(px(-8.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(github_row)
                    .children(public_row),
            )
            .when_some(error, |el, error| {
                el.child(
                    div()
                        .mt(px(10.0))
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.danger)
                        .child(error),
                )
            })
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Back", "new-project-back")
                            .id("new-project-back")
                            .when(busy, |el| el.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.back_from_new_project_scratch(cx)
                            })),
                    )
                    .child(
                        popover::btn_primary(&theme, create_label)
                            .id("new-project-create")
                            .when(!can_create, |el| el.opacity(0.5))
                            .when(can_create, |el| {
                                el.on_click(cx.listener(|this, _, _, cx| {
                                    this.submit_new_project_scratch(cx)
                                }))
                            }),
                    ),
            )
            .into_any_element();
        Some(popover::modal("new-project-scratch", viewport, card))
    }
}

/// `new-project-fixture` with `HALTERIO_FIXTURE_NEW_PROJECT`: `here` stops
/// at the folder list (the footer's New project here…); `ready`, `public`,
/// `signed-out`, `missing`, `relay`, `outdated`, `checking` and `invalid`
/// open the form with that `gh` answer.
#[cfg(feature = "project-palette-fixture")]
impl Shell {
    pub fn fixture_new_project(&mut self, cx: &mut Context<Self>) {
        use std::sync::atomic::{AtomicU8, Ordering};
        static STAGE: AtomicU8 = AtomicU8::new(0);
        let Ok(mode) = std::env::var("HALTERIO_FIXTURE_NEW_PROJECT") else {
            return;
        };
        match STAGE.load(Ordering::Relaxed) {
            0 => {
                self.open_add_space_on_device("local", cx);
                self.add_space_open_active(cx);
                STAGE.store(1, Ordering::Relaxed);
            }
            1 if mode != "here" => {
                self.add_space_open_scratch(cx);
                let Some(form) = self.new_project_scratch_mut() else {
                    return;
                };
                STAGE.store(2, Ordering::Relaxed);
                let name = if mode == "invalid" { "../" } else { "weather app" };
                let input = form.name.clone();
                form.check = match mode.as_str() {
                    "ready" | "public" => GhCheck::Known(GithubCliStatus::Ready {
                        login: Some("alex".into()),
                    }),
                    "signed-out" => GhCheck::Known(GithubCliStatus::SignedOut),
                    "missing" => GhCheck::Known(GithubCliStatus::Missing),
                    "relay" => GhCheck::Unavailable(GITHUB_OVER_RELAY_REFUSAL.into()),
                    "outdated" => GhCheck::Outdated,
                    "checking" => GhCheck::Checking,
                    _ => GhCheck::Known(GithubCliStatus::Ready { login: None }),
                };
                form.github = matches!(mode.as_str(), "ready" | "public");
                form.public = mode == "public";
                input.update(cx, |input, cx| input.set_text(name, cx));
                cx.notify();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "new_project_scratch_tests.rs"]
mod tests;
