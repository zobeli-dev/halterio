//! Copy a project to another computer (Phase 10 T14). Settings → Projects'
//! "Copy to another computer…" opens the new-project picker in copy mode:
//! the person picks a computer and a folder there, and this dialog shows
//! what the copy does before anything happens. The engine does the work
//! (`CopyProject`, `crates/engine/src/rpc/project_copy.rs`): it clones the
//! project's origin there on the branch it is on and, when asked, brings
//! the ignored files `.worktreeinclude` names. Those files (often `.env`)
//! go only over Direct Link; the checkbox says so and stays off otherwise.
//!
//! Not for Cloud projects or Cloud computers, phones or WSL distros that
//! aren't set up yet.

use halterio_proto::Device;
use halterio_proto::capabilities;
use halterio_proto::project_copy::{DIRECT_LINK_ONLY, ProjectCopyPlan, ProjectCopyResult};
use halterio_proto::worktree_env::{IncludeSkip, IncludeSkipReason};

use super::*;

/// The project being copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CopySource {
    pub space_id: String,
    pub device_id: String,
    pub name: String,
}

/// Whether `device` can take a copy of `source`'s project: another of the
/// person's own computers, not Cloud, not a phone, not a WSL distro that
/// isn't set up.
pub(super) fn is_target(source: &CopySource, device: &Device, state: &AppState) -> bool {
    device.id != source.device_id
        && is_copyable_computer(device, state)
        && super::wsl_machines::distro_of(&device.id).is_none()
}

/// A computer a project can be copied from or to.
pub(super) fn is_copyable_computer(device: &Device, state: &AppState) -> bool {
    !crate::cloud::is_cloud(device)
        && !crate::cloud::is_cloud_account(device)
        && !crate::cloud::is_cloud_session_device(device)
        && !state.is_cloud_computer(&device.id)
        && !device.supports(capabilities::CLOUD_COMPUTER)
        && !crate::remote_access::is_phone(&device.platform)
}

/// Whether this computer's engine reaches `device_id` end to end: itself, or
/// a Direct Link host it paired with (not one passed on by another host).
/// The engine checks the same before it reads a file.
fn reached_end_to_end(state: &AppState, device_id: &str) -> bool {
    state.local_device_id.as_deref() == Some(device_id)
        || state.devices.iter().any(|device| {
            device.id == device_id
                && device.supports(capabilities::DIRECT_LINK_HOST)
                && !device.supports(capabilities::RELAYED_DEVICE)
        })
}

/// Why ignored files can't come along, when they can't.
fn files_refused(state: &AppState, source: &str, target: &str) -> Option<&'static str> {
    (!(reached_end_to_end(state, source) && reached_end_to_end(state, target)))
        .then_some(DIRECT_LINK_ONLY)
}

/// The checkbox's label: "Also copy 2 ignored files".
fn files_label(count: usize) -> String {
    if count == 1 {
        "Also copy 1 ignored file".into()
    } else {
        format!("Also copy {count} ignored files")
    }
}

/// The files the checkbox would bring, as one line; long lists end in
/// "and N more".
fn files_line(plan: &ProjectCopyPlan) -> String {
    const SHOWN: usize = 5;
    let names: Vec<&str> = plan.copyable().map(|file| file.path.as_str()).collect();
    if names.len() <= SHOWN {
        return names.join(", ");
    }
    format!(
        "{} and {} more",
        names[..SHOWN].join(", "),
        names.len() - SHOWN
    )
}

fn reason_copy(reason: IncludeSkipReason) -> &'static str {
    match reason {
        IncludeSkipReason::Exists => "already there",
        IncludeSkipReason::Symlink => "a symlink",
        IncludeSkipReason::NotAFile => "not a file",
        IncludeSkipReason::TooLarge => "over 1 MB",
        IncludeSkipReason::OverLimit => "over the copy’s limit",
        IncludeSkipReason::Outside => "outside the project",
        IncludeSkipReason::Failed => "couldn’t be copied",
    }
}

/// The ignored files the plan lists but won't copy, with why.
fn skipped_line(skipped: &[IncludeSkip]) -> Option<String> {
    if skipped.is_empty() {
        return None;
    }
    let list: Vec<String> = skipped
        .iter()
        .take(5)
        .map(|skip| format!("{} ({})", skip.path, reason_copy(skip.reason)))
        .collect();
    let more = skipped.len().saturating_sub(5);
    let tail = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    Some(format!("Not copied: {}{tail}.", list.join(", ")))
}

/// The success toast.
fn done_copy(project: &str, computer: &str, result: &ProjectCopyResult) -> String {
    let mut copy = format!("Copied {project} to {computer}");
    match result.copied.len() {
        0 => copy.push('.'),
        1 => copy.push_str(" with 1 ignored file."),
        n => copy.push_str(&format!(" with {n} ignored files.")),
    }
    if let Some(skipped) = skipped_line(&result.skipped) {
        copy.push(' ');
        copy.push_str(&skipped);
    }
    copy
}

/// What the dialog says about the copy, from the plan.
fn plan_copy(plan: &ProjectCopyPlan, computer: &str, parent: &str) -> String {
    let branch = plan
        .branch
        .as_deref()
        .map_or_else(|| "its default branch".to_string(), str::to_string);
    let mut copy = format!("Clones origin on {branch} into {parent} on {computer}.");
    if plan.uncommitted {
        copy.push_str(" Uncommitted changes stay here: the copy has what’s on origin.");
    }
    copy
}

#[derive(Debug, Clone)]
enum PlanState {
    Loading,
    Ready(ProjectCopyPlan),
    Failed(SharedString),
}

pub(super) struct CopyDialog {
    source: CopySource,
    target: Device,
    parent: String,
    plan: PlanState,
    include_files: bool,
    running: bool,
    error: Option<SharedString>,
    _plan_task: Option<Task<()>>,
}

impl CopyDialog {
    /// The files asked for: the plan's copyable ones, when ticked.
    fn files(&self) -> Vec<String> {
        match (&self.plan, self.include_files) {
            (PlanState::Ready(plan), true) => {
                plan.copyable().map(|file| file.path.clone()).collect()
            }
            _ => Vec::new(),
        }
    }
}

impl Shell {
    /// Settings → Projects' "Copy to another computer…" on `space_id`.
    pub(super) fn open_copy_project(&mut self, space_id: &str, cx: &mut Context<Self>) {
        let source = {
            let state = self.state.read(cx);
            let Some(space) = state.spaces.iter().find(|space| space.id == space_id) else {
                return;
            };
            CopySource {
                space_id: space.id.clone(),
                device_id: space.device_id.clone(),
                name: space.display_name().to_string(),
            }
        };
        self.open_add_space_from_settings(cx);
        if let Some(flow) = self.add_space.as_mut() {
            flow.copy = Some(source);
        }
        cx.notify();
    }

    /// The picker's "Copy here": close it and ask the project's computer
    /// what the copy would do.
    pub(super) fn copy_project_into(
        &mut self,
        source: CopySource,
        target: Device,
        parent: String,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let local = self.state.read(cx).local_device_id.clone();
        self.close_add_space(cx);
        let mut params = serde_json::Map::new();
        params.insert("spaceId".into(), source.space_id.clone().into());
        if local.as_deref() != Some(source.device_id.as_str()) {
            params.insert("targetDeviceId".into(), source.device_id.clone().into());
        }
        let task = cx.spawn(async move |this, cx| {
            let reply = engine
                .client()
                .call_as::<ProjectCopyPlan>(methods::GET_PROJECT_COPY_PLAN, params.into())
                .await;
            this.update(cx, |shell, cx| {
                if let Some(dialog) = shell.copy_project.as_mut() {
                    dialog.plan = match reply {
                        Ok(plan) => PlanState::Ready(plan),
                        Err(err) => PlanState::Failed(
                            crate::user_error::rpc("read the project", &err).into(),
                        ),
                    };
                }
                cx.notify();
            })
            .ok();
        });
        self.copy_project = Some(CopyDialog {
            source,
            target,
            parent,
            plan: PlanState::Loading,
            include_files: false,
            running: false,
            error: None,
            _plan_task: Some(task),
        });
        cx.notify();
    }

    pub(super) fn close_copy_project(&mut self, cx: &mut Context<Self>) {
        self.copy_project = None;
        cx.notify();
    }

    fn toggle_copy_files(&mut self, cx: &mut Context<Self>) {
        let refused = self.copy_project.as_ref().and_then(|dialog| {
            files_refused(
                self.state.read(cx),
                &dialog.source.device_id,
                &dialog.target.id,
            )
        });
        if let Some(dialog) = self.copy_project.as_mut()
            && refused.is_none()
            && !dialog.running
        {
            dialog.include_files = !dialog.include_files;
            cx.notify();
        }
    }

    /// Run the copy on this computer's engine, then make the clone a
    /// project on the target computer.
    fn submit_copy_project(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let Some(dialog) = self.copy_project.as_mut() else {
            return;
        };
        let PlanState::Ready(plan) = &dialog.plan else {
            return;
        };
        if dialog.running || plan.blocker().is_some() {
            return;
        }
        dialog.running = true;
        dialog.error = None;
        let params = serde_json::json!({
            "spaceId": dialog.source.space_id,
            "sourceDeviceId": dialog.source.device_id,
            "targetDeviceId": dialog.target.id,
            "parent": dialog.parent,
            "files": dialog.files(),
        });
        let project = dialog.source.name.clone();
        let target = dialog.target.clone();
        cx.notify();
        // Detached: closing the dialog doesn't stop a clone halfway; its
        // result still arrives as a toast.
        cx.spawn(async move |this, cx| {
            let reply = engine
                .client()
                .call_as::<ProjectCopyResult>(methods::COPY_PROJECT, params)
                .await;
            this.update(cx, |shell, cx| {
                shell.finish_copy_project(engine, project, target, reply, cx)
            })
            .ok();
        })
        .detach();
    }

    fn finish_copy_project(
        &mut self,
        engine: crate::state::EngineHandle,
        project: String,
        target: Device,
        reply: Result<ProjectCopyResult, halterio_rpc::RpcError>,
        cx: &mut Context<Self>,
    ) {
        use crate::toast::{self, ToastKind};
        let open = self
            .copy_project
            .as_ref()
            .is_some_and(|dialog| dialog.running && dialog.target.id == target.id);
        let result = match reply {
            Ok(result) => result,
            Err(err) => {
                let error: SharedString = crate::user_error::rpc("copy the project", &err).into();
                if open && let Some(dialog) = self.copy_project.as_mut() {
                    dialog.running = false;
                    dialog.error = Some(error);
                } else {
                    toast::show(cx, ToastKind::Error, error);
                }
                cx.notify();
                return;
            }
        };
        if open {
            self.copy_project = None;
        }
        toast::show(
            cx,
            ToastKind::Success,
            done_copy(&project, &target.name, &result),
        );
        // The clone is a project on the target computer, listed in Settings.
        let params = serde_json::json!({
            "op": "createSpace",
            "spaceId": uuid::Uuid::new_v4().to_string(),
            "deviceId": target.id,
            "path": result.repo.path,
            "gitDetected": true,
        });
        cx.spawn(async move |_, cx| {
            if let Err(err) = engine.client().call(methods::MUTATE, params).await {
                cx.update(|cx| {
                    toast::show(
                        cx,
                        ToastKind::Error,
                        crate::user_error::rpc("add the copy as a project", &err),
                    )
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_copy_project(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let dialog = self.copy_project.as_ref()?;
        let state = self.state.read(cx);
        let refused = files_refused(state, &dialog.source.device_id, &dialog.target.id);
        let title = format!("Copy {} to {}", dialog.source.name, dialog.target.name);
        let running = dialog.running;
        let (body, blocked, plan): (SharedString, bool, Option<ProjectCopyPlan>) =
            match &dialog.plan {
                PlanState::Loading => ("Checking the project…".into(), true, None),
                PlanState::Failed(error) => (error.clone(), true, None),
                PlanState::Ready(plan) => match plan.blocker() {
                    Some(why) => (why.into(), true, Some(plan.clone())),
                    None => (
                        plan_copy(plan, &dialog.target.name, &dialog.parent).into(),
                        false,
                        Some(plan.clone()),
                    ),
                },
            };
        let body_is_error =
            matches!(dialog.plan, PlanState::Failed(_)) || (blocked && plan.is_some());
        let copyable = plan.as_ref().map_or(0, |plan| plan.copyable().count());
        let skipped: Vec<IncludeSkip> = plan
            .as_ref()
            .map(|plan| {
                plan.files
                    .iter()
                    .filter_map(|file| {
                        file.skip.map(|reason| IncludeSkip {
                            path: file.path.clone(),
                            reason,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let ticked = dialog.include_files && refused.is_none();
        let note: Option<(SharedString, bool)> = if running {
            Some(("Copying…".into(), false))
        } else {
            dialog.error.clone().map(|error| (error, true))
        };
        let small = |copy: SharedString, color: gpui::Hsla| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(px(17.0))
                .text_color(color)
                .child(copy)
        };

        let files = (!blocked && copyable > 0).then(|| {
            let line = plan.as_ref().map(files_line).unwrap_or_default();
            let enabled = refused.is_none() && !running;
            let row = div()
                .id("copy-project-files")
                .debug_selector(|| "copy-project-files".into())
                .flex()
                .items_start()
                .gap(px(8.0))
                .role(gpui::Role::CheckBox)
                .aria_label(SharedString::from(files_label(copyable)))
                .child(div().mt(px(2.0)).child(check_box(&theme, ticked)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(theme.text)
                                .child(files_label(copyable)),
                        )
                        .child(small(line.into(), theme.text_muted))
                        .children(refused.map(|why| small(why.into(), theme.text_muted))),
                );
            let row = if enabled {
                row.cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_copy_files(cx)))
            } else {
                row.opacity(0.6).cursor_default()
            };
            div().mt(px(12.0)).child(row)
        });
        let skipped = (!blocked)
            .then(|| skipped_line(&skipped))
            .flatten()
            .map(|line| {
                div()
                    .mt(px(8.0))
                    .child(small(line.into(), theme.text_muted))
            });

        let can_copy = !blocked && !running;
        let copy_button = popover::btn_primary(&theme, "Copy")
            .id("copy-project-submit")
            .debug_selector(|| "copy-project-submit".into());
        let copy_button = if can_copy {
            copy_button
                .on_click(cx.listener(|this, _, _, cx| this.submit_copy_project(cx)))
                .into_any_element()
        } else {
            copy_button.opacity(0.4).cursor_default().into_any_element()
        };

        let card = popover::dialog_card(&theme)
            .w(px(480.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_copy_project(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, &title))
            .child(div().mt(px(6.0)).child(if body_is_error {
                small(body, theme.danger)
            } else {
                popover::dialog_body(&theme, body)
            }))
            .children(files)
            .children(skipped)
            .children(note.map(|(copy, error)| {
                div().mt(px(8.0)).child(small(
                    copy,
                    if error {
                        theme.danger
                    } else {
                        theme.text_muted
                    },
                ))
            }))
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "copy-project-cancel")
                            .id("copy-project-cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_copy_project(cx))),
                    )
                    .child(copy_button),
            )
            .into_any_element();
        Some(popover::modal("copy-project-dialog", viewport, card))
    }
}

/// Fixture hook (`new-project-fixture`, `HALTERIO_COPY_PROJECT`): the
/// picker in copy mode on a folder of the Build server (`picker`), or the
/// dialog: ready to copy over Direct Link with the files ticked (`plan`),
/// through the account relay (`relay`), with unpushed commits (`blocked`),
/// or after a failed copy (`error`).
#[cfg(feature = "project-palette-fixture")]
impl Shell {
    pub fn fixture_copy_project(&mut self, which: &str, cx: &mut Context<Self>) {
        let linked = which != "relay";
        self.state.update(cx, |state, _| {
            for device in &mut state.devices {
                if device.id == "remote" && linked {
                    device.capabilities = vec![capabilities::DIRECT_LINK_HOST.into()];
                }
            }
        });
        let Some(space) = self.state.read(cx).spaces.first().cloned() else {
            return;
        };
        if which == "picker" {
            self.open_copy_project(&space.id, cx);
            let remote = self
                .state
                .read(cx)
                .devices
                .iter()
                .find(|device| device.id == "remote")
                .cloned();
            if let Some(remote) = remote {
                self.add_space_pick_device(remote, cx);
                self.add_space_goto_location("Projects".into(), Some("/projects".into()), cx);
            }
            return;
        }
        let Some(target) = self
            .state
            .read(cx)
            .devices
            .iter()
            .find(|device| device.id == "remote")
            .cloned()
        else {
            return;
        };
        let file = |path: &str, bytes: u64, skip: Option<IncludeSkipReason>| {
            halterio_proto::project_copy::ProjectCopyFile {
                path: path.into(),
                bytes,
                skip,
            }
        };
        let plan = ProjectCopyPlan {
            origin_url: Some("git@github.com:acme/fieldnotes.git".into()),
            branch: Some("feature/offline-sync".into()),
            branch_on_origin: true,
            unpushed: if which == "blocked" { 2 } else { 0 },
            uncommitted: true,
            has_include: true,
            files: vec![
                file(".env", 412, None),
                file("config/.env.local", 96, None),
                file(
                    "fixtures/large.sqlite",
                    8 << 20,
                    Some(IncludeSkipReason::TooLarge),
                ),
            ],
        };
        self.copy_project = Some(CopyDialog {
            source: CopySource {
                space_id: space.id.clone(),
                device_id: space.device_id.clone(),
                name: space.display_name().to_string(),
            },
            target,
            parent: "/projects".into(),
            plan: PlanState::Ready(plan),
            include_files: which == "plan" || which == "relay",
            running: false,
            error: (which == "error").then(|| {
                "Couldn’t copy the project. Something named fieldnotes already exists in /projects. Pick another folder."
                    .into()
            }),
            _plan_task: None,
        });
        cx.notify();
    }
}

/// A check box, ticked or not.
pub(super) fn check_box(theme: &Theme, ticked: bool) -> gpui::Div {
    let on_accent = gpui::hsla(0.66, 0.6, 0.14, 1.0);
    div()
        .flex_none()
        .size(px(14.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(if ticked {
            theme.accent
        } else {
            theme.text_muted.opacity(0.5) // contrast-exempt: checkbox border, not text
        })
        .flex()
        .items_center()
        .justify_center()
        .when(ticked, |mark| {
            mark.bg(theme.accent)
                .child(icon(icons::CHECK).size(px(10.0)).text_color(on_accent))
        })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use halterio_proto::project_copy::ProjectCopyFile;

    pub(in crate::shell) fn device(id: &str, platform: &str, capabilities: &[&str]) -> Device {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "platform": platform,
            "capabilities": capabilities,
        }))
        .unwrap()
    }

    fn state_with(devices: Vec<Device>) -> AppState {
        let mut state = AppState::default();
        state.local_device_id = Some("here".into());
        state.devices = devices;
        state
    }

    fn source() -> CopySource {
        CopySource {
            space_id: "s".into(),
            device_id: "here".into(),
            name: "app".into(),
        }
    }

    #[test]
    fn only_the_persons_other_computers_take_a_copy() {
        let mut state = state_with(Vec::new());
        state.set_cloud_computers(
            &serde_json::from_value(serde_json::json!({
                "computers": [{
                    "id": "cc-1", "name": "Cloud computer", "state": "ready",
                    "machine": "default", "createdAt": 0, "deviceId": "cloud-box",
                }],
            }))
            .unwrap(),
        );
        let source = source();
        let studio = device("studio", "macos", &[]);
        assert!(is_target(&source, &studio, &state));
        // The project's own computer, a Cloud computer (ordinary id, platform
        // linux), the Cloud account, a phone: not offered.
        assert!(!is_target(&source, &device("here", "macos", &[]), &state));
        assert!(!is_target(
            &source,
            &device("cloud-box", "linux", &[]),
            &state
        ));
        assert!(!is_target(
            &source,
            &device("relayed", "linux", &[capabilities::CLOUD_COMPUTER]),
            &state
        ));
        assert!(!is_target(
            &source,
            &device(
                "cloud",
                "cloud",
                &[halterio_proto::CLOUD_ACCOUNT_CAPABILITY]
            ),
            &state
        ));
        assert!(!is_target(&source, &device("phone", "ios", &[]), &state));
    }

    #[test]
    fn ignored_files_need_direct_link_at_both_ends() {
        let state = state_with(vec![
            device("linked", "linux", &[capabilities::DIRECT_LINK_HOST]),
            device(
                "distro",
                "linux",
                &[capabilities::DIRECT_LINK_HOST, capabilities::RELAYED_DEVICE],
            ),
            device("account", "macos", &[]),
        ]);
        assert_eq!(files_refused(&state, "here", "linked"), None);
        assert_eq!(files_refused(&state, "linked", "here"), None);
        // Through the account relay, or passed on by another host: refused.
        assert_eq!(
            files_refused(&state, "here", "account"),
            Some(DIRECT_LINK_ONLY)
        );
        assert_eq!(
            files_refused(&state, "account", "here"),
            Some(DIRECT_LINK_ONLY)
        );
        assert_eq!(
            files_refused(&state, "here", "distro"),
            Some(DIRECT_LINK_ONLY)
        );
        assert_eq!(
            files_refused(&state, "here", "unknown"),
            Some(DIRECT_LINK_ONLY)
        );
    }

    fn file(path: &str, skip: Option<IncludeSkipReason>) -> ProjectCopyFile {
        ProjectCopyFile {
            path: path.into(),
            bytes: 10,
            skip,
        }
    }

    #[test]
    fn the_dialog_lists_the_files_and_says_what_was_left_out() {
        let mut plan = ProjectCopyPlan {
            origin_url: Some("git@github.com:acme/app.git".into()),
            branch: Some("main".into()),
            branch_on_origin: true,
            files: vec![
                file(".env", None),
                file("big.bin", Some(IncludeSkipReason::TooLarge)),
            ],
            ..Default::default()
        };
        assert_eq!(files_line(&plan), ".env");
        assert_eq!(files_label(1), "Also copy 1 ignored file");
        assert_eq!(files_label(3), "Also copy 3 ignored files");
        assert_eq!(
            plan_copy(&plan, "Studio", "/home/me/code"),
            "Clones origin on main into /home/me/code on Studio."
        );
        plan.uncommitted = true;
        assert!(plan_copy(&plan, "Studio", "/c").contains("Uncommitted changes stay here"));
        plan.files = (0..7).map(|ix| file(&format!("f{ix}"), None)).collect();
        assert_eq!(files_line(&plan), "f0, f1, f2, f3, f4 and 2 more");

        let result = ProjectCopyResult {
            repo: serde_json::from_value(serde_json::json!({
                "path": "/home/me/code/app", "name": "app", "defaultBranch": "main",
            }))
            .unwrap(),
            copied: vec![".env".into()],
            skipped: vec![IncludeSkip {
                path: "big.bin".into(),
                reason: IncludeSkipReason::TooLarge,
            }],
        };
        assert_eq!(
            done_copy("app", "Studio", &result),
            "Copied app to Studio with 1 ignored file. Not copied: big.bin (over 1 MB)."
        );
    }

    #[test]
    fn only_ticked_files_are_asked_for() {
        let plan = ProjectCopyPlan {
            files: vec![
                file(".env", None),
                file("big.bin", Some(IncludeSkipReason::TooLarge)),
            ],
            ..Default::default()
        };
        let mut dialog = CopyDialog {
            source: source(),
            target: device("studio", "macos", &[]),
            parent: "/c".into(),
            plan: PlanState::Ready(plan),
            include_files: false,
            running: false,
            error: None,
            _plan_task: None,
        };
        assert!(dialog.files().is_empty());
        dialog.include_files = true;
        assert_eq!(dialog.files(), [".env"]);
    }

    /// The engine side of a shell under test: requests come out of
    /// `requests`, answers go in through `reply`.
    pub(in crate::shell) struct FakeEngine {
        runtime: tokio::runtime::Runtime,
        requests: tokio::sync::mpsc::Receiver<String>,
        replies: tokio::sync::mpsc::Sender<String>,
    }

    impl FakeEngine {
        pub(in crate::shell) fn take(
            &mut self,
            method: &str,
            cx: &mut gpui::TestAppContext,
        ) -> Vec<serde_json::Value> {
            let mut found = Vec::new();
            loop {
                cx.run_until_parked();
                let Ok(request) = self.requests.try_recv() else {
                    return found;
                };
                let request: serde_json::Value = serde_json::from_str(&request).unwrap();
                if request["method"] == method {
                    found.push(request);
                } else {
                    self.reply(&request, serde_json::json!({}));
                }
            }
        }

        pub(in crate::shell) fn reply(&self, request: &serde_json::Value, ok: serde_json::Value) {
            self.send(serde_json::json!({ "id": request["id"], "ok": ok }));
        }

        pub(in crate::shell) fn fail(&self, request: &serde_json::Value, err: &str) {
            self.send(serde_json::json!({ "id": request["id"], "err": err }));
        }

        fn send(&self, reply: serde_json::Value) {
            self.runtime.block_on(async {
                self.replies.send(reply.to_string()).await.unwrap();
                while self.replies.capacity() < self.replies.max_capacity() {
                    tokio::task::yield_now().await;
                }
            });
        }
    }

    pub(in crate::shell) fn shell(
        cx: &mut gpui::TestAppContext,
    ) -> (gpui::WindowHandle<Shell>, tempfile::TempDir, FakeEngine) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (out, requests) = tokio::sync::mpsc::channel(64);
        let (replies, inbound) = tokio::sync::mpsc::channel(64);
        let engine = {
            let _guard = runtime.enter();
            crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound))
        };
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
        });
        let data_dir = dir.path().to_path_buf();
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| crate::state::AppState::new());
            Shell::new(
                state,
                crate::EngineBootConfig {
                    data_dir,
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
                shell.state.update(cx, |state, _| {
                    state.local_device_id = Some("here".into());
                    state.devices = vec![
                        device("here", "macos", &[]),
                        device("studio", "linux", &[capabilities::DIRECT_LINK_HOST]),
                    ];
                    state.spaces = vec![
                        serde_json::from_value(serde_json::json!({
                            "id": "s", "deviceId": "here", "path": "/Users/me/app",
                            "createdAt": "2026-11-20T00:00:00Z",
                        }))
                        .unwrap(),
                    ];
                    state.set_test_engine(engine);
                });
            })
            .unwrap();
        (
            window,
            dir,
            FakeEngine {
                runtime,
                requests,
                replies,
            },
        )
    }

    fn ready_plan() -> serde_json::Value {
        serde_json::json!({
            "originUrl": "git@github.com:acme/app.git",
            "branch": "main",
            "branchOnOrigin": true,
            "files": [
                { "path": ".env", "bytes": 12 },
                { "path": "big.bin", "bytes": 5000000, "skip": "tooLarge" },
            ],
        })
    }

    #[gpui::test]
    fn picking_a_folder_shows_the_plan_and_copy_runs_on_this_engine(cx: &mut gpui::TestAppContext) {
        let (window, _dir, mut engine) = shell(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.open_copy_project("s", cx);
                let copy = shell.add_space.as_ref().unwrap().copy.clone().unwrap();
                assert_eq!(copy.name, "app");
                let studio = shell.state.read(cx).devices[1].clone();
                shell.copy_project_into(copy, studio, "/home/me/code".into(), cx);
                assert!(shell.add_space.is_none(), "the picker closes");
            })
            .unwrap();
        let plan = engine.take(methods::GET_PROJECT_COPY_PLAN, cx);
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0]["params"]["spaceId"], "s");
        // The project is on this computer: no routing.
        assert!(plan[0]["params"].get("targetDeviceId").is_none());
        engine.reply(&plan[0], ready_plan());
        cx.run_until_parked();

        // Off by default; ticked, only the copyable file is asked for.
        window
            .update(cx, |shell, _, cx| {
                assert!(matches!(
                    shell.copy_project.as_ref().unwrap().plan,
                    PlanState::Ready(_)
                ));
                shell.toggle_copy_files(cx);
                shell.submit_copy_project(cx);
            })
            .unwrap();
        let copy = engine.take(methods::COPY_PROJECT, cx);
        assert_eq!(copy.len(), 1);
        let params = &copy[0]["params"];
        assert_eq!(params["sourceDeviceId"], "here");
        assert_eq!(params["targetDeviceId"], "studio");
        assert_eq!(params["parent"], "/home/me/code");
        assert_eq!(params["files"], serde_json::json!([".env"]));

        // A refusal stays in the dialog, and Copy can be pressed again.
        engine.fail(
            &copy[0],
            "Something named app already exists in /home/me/code. Pick another folder.",
        );
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let dialog = shell.copy_project.as_ref().unwrap();
                assert!(!dialog.running);
                assert!(dialog.error.as_ref().unwrap().contains("already exists"));
                shell.submit_copy_project(cx);
            })
            .unwrap();
        let copy = engine.take(methods::COPY_PROJECT, cx);
        engine.reply(
            &copy[0],
            serde_json::json!({
                "repo": { "path": "/home/me/code/app", "name": "app", "defaultBranch": "main" },
                "copied": [".env"],
                "skipped": [],
            }),
        );
        // The clone becomes a project on the other computer.
        let mutate = engine.take(methods::MUTATE, cx);
        assert_eq!(mutate.len(), 1);
        assert_eq!(mutate[0]["params"]["op"], "createSpace");
        assert_eq!(mutate[0]["params"]["deviceId"], "studio");
        assert_eq!(mutate[0]["params"]["path"], "/home/me/code/app");
        window
            .update(cx, |shell, _, _| assert!(shell.copy_project.is_none()))
            .unwrap();
    }

    #[gpui::test]
    fn a_blocked_plan_offers_no_copy(cx: &mut gpui::TestAppContext) {
        let (window, _dir, mut engine) = shell(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.open_copy_project("s", cx);
                let copy = shell.add_space.as_ref().unwrap().copy.clone().unwrap();
                let studio = shell.state.read(cx).devices[1].clone();
                shell.copy_project_into(copy, studio, "/home/me/code".into(), cx);
            })
            .unwrap();
        let plan = engine.take(methods::GET_PROJECT_COPY_PLAN, cx);
        let mut blocked = ready_plan();
        blocked["unpushed"] = 2.into();
        engine.reply(&plan[0], blocked);
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| shell.submit_copy_project(cx))
            .unwrap();
        assert!(engine.take(methods::COPY_PROJECT, cx).is_empty());
    }
}
