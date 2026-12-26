//! The new-session canvas's side pane and explorer. With no chat yet, the
//! canvas owns them per project under its panel key (`space-canvas:{id}`,
//! see [`crate::state::canvas_panel_key`]): the explorer browses the
//! project's folder and the pane hosts terminals and browsers. Surfaces that
//! read a chat's checkout (Diffs, History) wait for the chat.
use super::*;

impl Shell {
    /// [`Self::panel_key`] for layout code without `cx`: the open chat's, or
    /// the canvas's as of the last state sync.
    pub(super) fn layout_panel_key(&self) -> &str {
        if self.active_chat.is_empty() {
            &self.canvas_panel_key
        } else {
            &self.active_chat
        }
    }

    /// Whether the explorer has a folder to browse: the open chat's checkout,
    /// or the canvas's project (the project-less canvas has none).
    pub(super) fn files_available(&self, cx: &App) -> bool {
        if !self.active_chat.is_empty() {
            return true;
        }
        let key = self.panel_key(cx);
        crate::state::canvas_panel_space(&key)
            .is_some_and(|space_id| self.state.read(cx).space_row(space_id).is_some())
    }

    /// Diffs and History read the open chat's checkout, and only where the
    /// project has git.
    pub(super) fn git_surfaces_available(&self, cx: &App) -> bool {
        !self.active_chat.is_empty() && self.space_git_detected(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::client::FilesRequestContext;
    use gpui::TestAppContext;

    fn space(id: &str) -> halterio_proto::Space {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": id,
            "path": format!("/projects/{id}"),
            "deviceId": "local",
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z",
        }))
        .unwrap()
    }

    #[gpui::test]
    fn the_canvas_opens_its_own_pane_and_explorer_per_project(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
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
            .update(cx, |shell, window, cx| {
                shell.reduced_motion = true;
                // The project-less canvas: a pane, but no folder to browse.
                assert!(!shell.files_available(cx));
                shell.toggle_right_pane(cx);
                assert!(shell.right_pane_open(cx));
                shell.toggle_files_panel(window, cx);
                assert!(!shell.files_panel_open(cx));
                assert!(shell.files.is_empty());
                shell.toggle_right_pane(cx);
                assert!(!shell.right_pane_open(cx));
            })
            .unwrap();
        // Each selection lands before the next step, as the shell's state
        // observer runs between updates.
        let select = |cx: &mut TestAppContext, space_id: &str| {
            let space_id = space_id.to_owned();
            window
                .update(cx, |shell, _, cx| {
                    shell.state.update(cx, |state, cx| {
                        state.local_device_id = Some("local".into());
                        state.spaces = vec![space("alpha"), space("beta")];
                        state.selected_space = Some(space_id);
                        cx.notify();
                    })
                })
                .unwrap();
        };
        select(cx, "alpha");
        window
            .update(cx, |shell, window, cx| {
                assert_eq!(
                    shell.layout_panel_key(),
                    crate::state::canvas_panel_key(Some("alpha"))
                );
                assert!(shell.files_available(cx));
                assert!(!shell.git_surfaces_available(cx));
                shell.toggle_files_panel(window, cx);
                assert!(shell.files_panel_open(cx));
                let key = crate::state::canvas_panel_key(Some("alpha"));
                assert_eq!(shell.files[&key].read(cx).chat_id(), key);
                let context = FilesRequestContext::for_chat(shell.state.read(cx), &key).unwrap();
                assert_eq!(context.target.space_id.as_deref(), Some("alpha"));
                assert_eq!(context.target.chat_id, None);
                assert_eq!(context.target_device_id, None);
                assert_eq!(context.cwd, "/projects/alpha");
                assert!(shell.files_visible_width(cx) > 0.0);
            })
            .unwrap();

        // Another project's canvas starts with its own panels closed, and
        // the first keeps its explorer for the return trip.
        select(cx, "beta");
        window
            .update(cx, |shell, _, cx| {
                assert!(!shell.files_panel_open(cx));
                assert_eq!(shell.files_visible_width(cx), 0.0);
            })
            .unwrap();
        select(cx, "alpha");
        window
            .update(cx, |shell, _, cx| assert!(shell.files_panel_open(cx)))
            .unwrap();
    }
}
