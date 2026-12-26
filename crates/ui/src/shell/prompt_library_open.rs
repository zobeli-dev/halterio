//! The shell's side of the prompt library (IM21, [`crate::prompt_library`]):
//! its shortcut from outside a composer, and the command palette's "Open
//! prompt library". Both open it over the session's main composer; a side
//! chat's composer opens its own when it has focus.

use super::*;

impl Shell {
    pub(super) fn can_open_prompt_library(&self, cx: &App) -> bool {
        matches!(self.route, Route::Chat) && crate::prompt_library::available(cx)
    }

    pub(super) fn open_prompt_library(&mut self, cx: &mut Context<Self>) {
        if !self.can_open_prompt_library(cx) || self.overlay_owns_keyboard(cx) {
            return;
        }
        self.composer
            .update(cx, |composer, cx| composer.toggle_prompt_library(cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Keystroke, Modifiers, TestAppContext};

    /// Mod+Shift+H as gpui reports it: a letter keeps Shift (only shifted
    /// punctuation and digits arrive as their character; see
    /// `settings::shifted_keys`).
    fn press() -> Keystroke {
        let mac = cfg!(target_os = "macos");
        Keystroke {
            modifiers: Modifiers {
                platform: mac,
                control: !mac,
                shift: true,
                ..Default::default()
            },
            key: "h".into(),
            key_char: None,
        }
    }

    #[gpui::test]
    fn its_key_opens_the_library_and_closes_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            settings::init(settings::UiSettings::default(), dir.path(), cx);
        });
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.data_dir = Some(dir.path().into());
                state
            });
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir: dir.path().into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: halterio_proto::HarnessId::ClaudeCode,
                },
                cx,
            )
        });
        cx.run_until_parked();
        let window = cx.window_handle();
        let open = |cx: &mut gpui::VisualTestContext| {
            shell.read_with(cx, |shell, cx| {
                shell.composer.read(cx).prompt_library_open()
            })
        };
        assert!(!open(cx));
        cx.dispatch_keystroke(window, press());
        cx.run_until_parked();
        assert!(open(cx), "the default key opens it");
        cx.dispatch_keystroke(window, press());
        cx.run_until_parked();
        assert!(!open(cx), "the same key closes it");
    }
}
