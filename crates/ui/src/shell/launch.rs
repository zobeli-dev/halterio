//! Saved launches (IM49): a launch slot's keys run its automation on this
//! device and open the run's session
//! ([`crate::automations::launch_slots`]).

use std::collections::HashSet;
use std::time::Duration;

use gpui::{App, Context, Global};

use super::Shell;
use crate::automations::launch_slots::{self, Launched};

/// The slots whose launch is in flight. A held key repeats the action, and a
/// second press before the session opens would queue another full run.
#[derive(Default)]
struct InFlight(HashSet<usize>);

impl Global for InFlight {}

/// How long a slot stays busy after the engine answered, so key repeats of
/// the press that launched it are dropped too.
const COOLDOWN: Duration = Duration::from_millis(1500);

fn in_flight(slot: usize, cx: &mut App) -> bool {
    cx.default_global::<InFlight>().0.contains(&slot)
}

fn set_in_flight(slot: usize, busy: bool, cx: &mut App) {
    let slots = &mut cx.default_global::<InFlight>().0;
    if busy {
        slots.insert(slot);
    } else {
        slots.remove(&slot);
    }
}

impl Shell {
    pub(super) fn launch_automation(&mut self, slot: usize, cx: &mut Context<Self>) {
        // An open picker or palette owns the keyboard, as for the jumps.
        if self.overlay_owns_keyboard(cx) {
            return;
        }
        if in_flight(slot, cx) {
            return;
        }
        let Some(launch) = crate::settings::current(cx).launches.get(slot).cloned() else {
            crate::toast::info(
                cx,
                "Nothing is on this shortcut yet. Put an automation on it from its page.",
            );
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        set_in_flight(slot, true, cx);
        cx.spawn(async move |this, cx| {
            let launched = launch_slots::run(engine.client(), &launch.automation_id).await;
            let _ = this.update(cx, |shell, cx| {
                let launched = match launched {
                    Ok(Launched::Ran(name, what)) => {
                        if name != launch.name {
                            crate::settings::update(
                                crate::settings::SavePolicy::Debounced,
                                cx,
                                |s| {
                                    s.launches.rename(&launch.automation_id, &name);
                                },
                            );
                        }
                        Ok(*what)
                    }
                    other => other,
                };
                match launched {
                    Ok(Launched::Session(chat)) => shell.open_chat(chat, cx),
                    Ok(Launched::Notice(text)) => crate::toast::info(cx, text),
                    Ok(Launched::Ran(..)) => {}
                    Ok(Launched::Failed(message)) | Err(message) => {
                        crate::toast::error(cx, message)
                    }
                }
            });
            cx.background_executor().timer(COOLDOWN).await;
            let _ = cx.update(|cx| set_in_flight(slot, false, cx));
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use super::super::*;
    use crate::settings::{ShortcutId, UiSettings, platform_combo};

    /// The whole path from a recorded combo to the shell, without an engine:
    /// an empty slot says so, and a filled one needs the engine.
    #[gpui::test]
    fn launch_keys_reach_the_shell(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut saved = UiSettings::default();
        saved.keymap.set(ShortcutId::Launch(0), "mod-alt-1".into());
        saved.keymap.set(ShortcutId::Launch(1), "mod-alt-2".into());
        saved
            .launches
            .assign("aut_nightly", "Nightly audit", Some(1));
        let keymap = saved.keymap.clone();
        cx.update(|cx| {
            settings::init(saved, dir.path(), cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            apply_keymap(cx, &keymap, ComposerSendBehavior::default());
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
        cx.run_until_parked();
        let toasts = |cx: &mut TestAppContext| -> Vec<String> {
            cx.update(|cx| crate::toast::messages(cx))
                .iter()
                .map(ToString::to_string)
                .collect()
        };
        cx.simulate_keystrokes(window.into(), &platform_combo("mod-alt-1"));
        cx.run_until_parked();
        assert_eq!(
            toasts(cx),
            ["Nothing is on this shortcut yet. Put an automation on it from its page."]
        );
        cx.simulate_keystrokes(window.into(), &platform_combo("mod-alt-2"));
        cx.run_until_parked();
        assert_eq!(toasts(cx).len(), 2, "{:?}", toasts(cx));
        assert!(
            crate::user_error::is_engine_unavailable(&toasts(cx)[1]),
            "{:?}",
            toasts(cx)
        );
        // While a slot's launch is in flight, its keys (a held key's
        // repeats, a second press) do nothing; other slots still work.
        cx.update(|cx| super::set_in_flight(1, true, cx));
        cx.simulate_keystrokes(window.into(), &platform_combo("mod-alt-2"));
        cx.simulate_keystrokes(window.into(), &platform_combo("mod-alt-2"));
        cx.run_until_parked();
        assert_eq!(toasts(cx).len(), 2, "{:?}", toasts(cx));
        cx.simulate_keystrokes(window.into(), &platform_combo("mod-alt-1"));
        cx.run_until_parked();
        assert_eq!(toasts(cx).len(), 3, "{:?}", toasts(cx));
        cx.update(|cx| super::set_in_flight(1, false, cx));
        cx.simulate_keystrokes(window.into(), &platform_combo("mod-alt-2"));
        cx.run_until_parked();
        assert_eq!(toasts(cx).len(), 4, "{:?}", toasts(cx));
    }
}
