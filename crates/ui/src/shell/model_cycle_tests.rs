//! The favorite-model shortcuts end to end: the app keymap as `apply_keymap`
//! binds it, and the press as gpui reports it on a U.S. keyboard (the
//! shifted character, Shift cleared; see `settings::shifted_keys`), not the
//! keymap's own spelling. Pressing "cmd-shift-." here would pass while the
//! real key did nothing, which is how the first version shipped.

use super::*;
use crate::settings::composer::{ComposerDefaults, FavoriteModel};
use gpui::{Keystroke, Modifiers, TestAppContext};
use halterio_proto::HarnessId;

/// Mod+Shift+`key` as gpui delivers it: `>` for `.`, `<` for `,`.
fn reported_press(shifted: &str) -> Keystroke {
    let mac = cfg!(target_os = "macos");
    Keystroke {
        modifiers: Modifiers {
            platform: mac,
            control: !mac,
            ..Default::default()
        },
        key: shifted.into(),
        key_char: None,
    }
}

fn shell_on_the_canvas(
    dir: &std::path::Path,
    keymap: &KeymapConfig,
    cx: &mut TestAppContext,
) -> gpui::WindowHandle<Shell> {
    let mut defaults = ComposerDefaults::default();
    defaults.favorites = ["opus", "fable"]
        .into_iter()
        .map(|model| FavoriteModel {
            harness: HarnessId::ClaudeCode,
            model: model.into(),
        })
        .collect();
    defaults.remember_model(HarnessId::ClaudeCode, "opus".into(), "Opus".into());
    defaults.save(dir).unwrap();
    let mut saved = settings::UiSettings::default();
    saved.keymap = keymap.clone();
    cx.update(|cx| {
        halterio_editor::init(cx);
        cx.set_global(Theme::default());
        crate::app_menus::init(cx);
        settings::init(saved, dir, cx);
    });
    let window = cx.add_window(|_, cx| {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.data_dir = Some(dir.into());
            state
        });
        Shell::new(
            state,
            EngineBootConfig {
                data_dir: dir.into(),
                ipc_port: 0,
                edge_url: "http://127.0.0.1:1".into(),
                edge_token: None,
                org_id: None,
                workos_client_id: None,
                default_harness: HarnessId::ClaudeCode,
            },
            cx,
        )
    });
    cx.run_until_parked();
    window
}

fn canvas_model(window: gpui::WindowHandle<Shell>, cx: &mut TestAppContext) -> Option<String> {
    window
        .read_with(cx, |shell, cx| {
            assert_eq!(shell.state.read(cx).selected_chat, None, "on the canvas");
            shell
                .composer
                .read(cx)
                .pickers()
                .read(cx)
                .resolved(cx)
                .model
        })
        .unwrap()
}

#[gpui::test]
fn the_default_keys_cycle_stars_on_the_canvas_as_the_platform_reports_them(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell_on_the_canvas(dir.path(), &KeymapConfig::default(), cx);
    assert_eq!(canvas_model(window, cx).as_deref(), Some("opus"));
    cx.dispatch_keystroke(window.into(), reported_press(">"));
    assert_eq!(canvas_model(window, cx).as_deref(), Some("fable"));
    cx.dispatch_keystroke(window.into(), reported_press(">"));
    assert_eq!(canvas_model(window, cx).as_deref(), Some("opus"), "wraps");
    cx.dispatch_keystroke(window.into(), reported_press("<"));
    assert_eq!(canvas_model(window, cx).as_deref(), Some("fable"));
}

/// A keymap holding the spelling the recorder used to store ("mod->") still
/// binds (loading also heals it to "mod-shift-.").
#[gpui::test]
fn an_older_spelling_still_cycles(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut keymap = KeymapConfig::default();
    keymap.set(settings::ShortcutId::NextModel, "mod->".into());
    let window = shell_on_the_canvas(dir.path(), &keymap, cx);
    cx.dispatch_keystroke(window.into(), reported_press(">"));
    assert_eq!(canvas_model(window, cx).as_deref(), Some("fable"));
}

/// Show keyboard shortcuts (Mod+Shift+/) had the same dead binding.
#[gpui::test]
fn the_shortcut_sheet_opens_from_its_key(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell_on_the_canvas(dir.path(), &KeymapConfig::default(), cx);
    cx.dispatch_keystroke(window.into(), reported_press("?"));
    let open = window
        .read_with(cx, |shell, _| shell.shortcut_sheet.is_some())
        .unwrap();
    assert!(open);
}
