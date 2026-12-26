//! Saved launches (IM49): a manual automation on a keyboard shortcut.
//!
//! A launch is an ordinary automation (agent, project, prompt, a fresh
//! worktree and the permissions it was saved with); there is no second
//! store. Nine slots: [`LaunchSlots`] in `ui-settings.json` says which
//! automation each holds on this device, and [`KeymapConfig::launch`] the
//! keys, none until the person records some (Settings → Shortcuts → Saved
//! launches). Pressing them runs the automation here, as Run now does, and
//! opens the run's session. In-app only, not a global hotkey; automations on
//! a Cloud computer can't be put on a slot.

use gpui::{Action, App, KeyBinding, Keystroke};
use halterio_proto::automations::{AutomationRun, AutomationsSnapshot, RunStatus};
use halterio_rpc::{RpcClient, methods};
use serde::{Deserialize, Serialize};

use crate::settings::{KeymapConfig, LAUNCH_SLOTS, ShortcutId, platform_combo};

/// Run the automation on this (zero-based) launch slot.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = automations, no_json)]
pub struct LaunchAutomation(pub usize);

/// One slot: the automation and its name when it was put there (the
/// Shortcuts page shows it without the automation list at hand).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LaunchSlot {
    pub automation_id: String,
    pub name: String,
}

impl LaunchSlot {
    fn is_empty(&self) -> bool {
        self.automation_id.is_empty()
    }
}

/// Every slot, always [`LAUNCH_SLOTS`] long. Reading it never fails: a
/// malformed entry reads as an empty slot, so it can't take the rest of
/// `ui-settings.json` down with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct LaunchSlots(Vec<LaunchSlot>);

impl Default for LaunchSlots {
    fn default() -> Self {
        Self(vec![LaunchSlot::default(); LAUNCH_SLOTS])
    }
}

impl<'de> Deserialize<'de> for LaunchSlots {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let mut slots: Vec<LaunchSlot> = value
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .take(LAUNCH_SLOTS)
                    .map(|item| serde_json::from_value(item.clone()).unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default();
        slots.resize(LAUNCH_SLOTS, LaunchSlot::default());
        Ok(Self(slots))
    }
}

impl LaunchSlots {
    /// The slot's automation, if it holds one.
    pub fn get(&self, slot: usize) -> Option<&LaunchSlot> {
        self.0.get(slot).filter(|s| !s.is_empty())
    }

    /// The slot `automation_id` is on.
    pub fn slot_of(&self, automation_id: &str) -> Option<usize> {
        self.0
            .iter()
            .position(|s| !s.is_empty() && s.automation_id == automation_id)
    }

    /// Put the automation on `slot` (taking it off any other), or off every
    /// slot with `None`. A slot holds one automation: whatever was on it goes.
    pub fn assign(&mut self, automation_id: &str, name: &str, slot: Option<usize>) {
        for s in &mut self.0 {
            if s.automation_id == automation_id {
                *s = LaunchSlot::default();
            }
        }
        if let Some(s) = slot.and_then(|slot| self.0.get_mut(slot)) {
            *s = LaunchSlot {
                automation_id: automation_id.to_string(),
                name: name.to_string(),
            };
        }
    }

    /// Keep a renamed automation's name current. Whether anything changed.
    pub fn rename(&mut self, automation_id: &str, name: &str) -> bool {
        let mut changed = false;
        for s in &mut self.0 {
            if s.automation_id == automation_id && s.name != name {
                s.name = name.to_string();
                changed = true;
            }
        }
        changed
    }
}

/// Bind the launch slots that have keys. A combo gpui can't parse binds
/// nothing (a launch has no default to fall back to).
pub(crate) fn bind_keys(cx: &mut App, keymap: &KeymapConfig) {
    cx.bind_keys(bindings(keymap));
}

fn bindings(keymap: &KeymapConfig) -> Vec<KeyBinding> {
    (0..LAUNCH_SLOTS)
        .filter_map(|slot| {
            let combo = keymap.get(ShortcutId::Launch(slot));
            if combo.is_empty() {
                return None;
            }
            let combo = platform_combo(combo);
            if Keystroke::parse(&combo).is_err() {
                tracing::warn!(%combo, slot, "unparseable launch shortcut; not bound");
                return None;
            }
            Some(KeyBinding::new(&combo, LaunchAutomation(slot), None))
        })
        .collect()
}

/// What a launch did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Launched {
    /// The automation's name now, so the Shortcuts page keeps up with a
    /// rename ([`LaunchSlots::rename`]), and what happened.
    Ran(String, Box<Launched>),
    /// It runs: open this session.
    Session(String),
    /// It didn't start a session (queued, skipped): say so.
    Notice(String),
    /// The run failed to start: the sentence to show as an error.
    Failed(String),
}

const ACTION: &str = "start the launch";

/// Run `automation_id` on this device, as Run now does. Every failure comes
/// back as the sentence to show.
pub(crate) async fn run(client: &RpcClient, automation_id: &str) -> Result<Launched, String> {
    let snapshot: AutomationsSnapshot = client
        .call_as(methods::LIST_AUTOMATIONS, serde_json::json!({}))
        .await
        .map_err(|err| crate::user_error::rpc(ACTION, &err))?;
    let readable = |message: &str| {
        crate::user_error::sentence(
            ACTION,
            &crate::user_error::Cause::Readable(message.to_string()),
        )
    };
    let Some(view) = snapshot.automation(automation_id) else {
        return Err(readable(
            "Its automation was deleted. Put another on this shortcut from its page",
        ));
    };
    if !view.automation.enabled {
        return Err(readable(&format!(
            "“{}” is turned off. Turn it on on its page",
            view.automation.name
        )));
    }
    let reply: serde_json::Value = client
        .call(
            methods::RUN_AUTOMATION,
            serde_json::json!({ "id": automation_id, "source": "Shortcut" }),
        )
        .await
        .map_err(|err| crate::user_error::rpc(ACTION, &err))?;
    let runs: Vec<AutomationRun> =
        serde_json::from_value(reply["runs"].clone()).unwrap_or_default();
    let name = view.automation.name.clone();
    let what = outcome(&name, runs.first());
    Ok(Launched::Ran(name, Box::new(what)))
}

/// What the person sees for the run a launch started.
fn outcome(name: &str, run: Option<&AutomationRun>) -> Launched {
    match run {
        // RunAutomation answers with the run even when starting it failed
        // (an archived target session, an agent that wouldn't start).
        Some(run)
            if matches!(
                run.status,
                RunStatus::Failed | RunStatus::TimedOut | RunStatus::Cancelled
            ) =>
        {
            let action = format!("start “{name}”");
            Launched::Failed(match &run.error {
                Some(error) => crate::user_error::describe(&action, error),
                None => format!("Couldn’t {action}."),
            })
        }
        Some(run) if run.status == RunStatus::Queued => Launched::Notice(format!(
            "“{name}” is queued: it starts when a slot frees up."
        )),
        Some(run) if run.status == RunStatus::Skipped => {
            Launched::Notice(format!("“{name}” didn’t start. {}.", run.headline()))
        }
        // Only a live run has a session to open.
        Some(AutomationRun {
            chat_id: Some(chat),
            status,
            ..
        }) if status.is_live() => Launched::Session(chat.clone()),
        _ => Launched::Notice(format!("“{name}” started.")),
    }
}

// ---- the automation's page -------------------------------------------------

impl super::AutomationsPage {
    /// Fixtures (`HALTERIO_AUTOMATIONS=launch|launch-menu`): the first
    /// automation on Launch 1 with keys, and the second on Launch 2 without,
    /// the first one's page open (and its shortcut menu).
    pub(super) fn fixture_launch(&mut self, menu: bool, cx: &mut gpui::Context<Self>) {
        let automations: Vec<(String, String)> = self
            .snapshot
            .as_ref()
            .map(|s| {
                s.automations
                    .iter()
                    .map(|v| (v.automation.id.clone(), v.automation.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |s| {
            for (slot, (id, name)) in automations.iter().take(2).enumerate() {
                s.launches.assign(id, name, Some(slot));
            }
            s.keymap.set(ShortcutId::Launch(0), "mod-alt-1".into());
        });
        if let Some((id, _)) = automations.first() {
            let runs = std::mem::take(&mut self.runs);
            self.open_automation(id, cx);
            self.runs = runs;
            self.runs_for = Some(id.clone());
        }
        if menu {
            self.selects.launch.open(1);
        }
    }

    /// The automation page's shortcut picker, beside Test: which launch slot
    /// this automation is on. Only for a saved automation on this device.
    pub(super) fn render_launch_select(
        &mut self,
        theme: &crate::theme::Theme,
        cx: &mut gpui::Context<Self>,
    ) -> Option<gpui::AnyElement> {
        use gpui::IntoElement as _;
        if self.target.is_some() {
            return None;
        }
        let draft = self.draft.as_ref()?;
        let id = draft.id()?.to_string();
        let name = draft.base.name.clone();
        let settings = crate::settings::current(cx);
        let slots = &settings.launches;
        let current = slots.slot_of(&id);
        let mut options = vec![crate::settings::widgets::SelectOption::new("No shortcut")];
        for slot in 0..LAUNCH_SLOTS {
            let combo = settings.keymap.get(ShortcutId::Launch(slot));
            let label = if combo.is_empty() {
                format!("Launch {}", slot + 1)
            } else {
                format!(
                    "Launch {} · {}",
                    slot + 1,
                    crate::settings::badge_combo(combo)
                )
            };
            let mut option = crate::settings::widgets::SelectOption::new(label);
            match slots.get(slot) {
                Some(other) if other.automation_id != id => {
                    option = option.detail(format!("replaces “{}”", other.name));
                }
                _ if combo.is_empty() => option = option.detail("no keys yet"),
                _ => {}
            }
            options.push(option);
        }
        let select = crate::settings::widgets::select(
            "automation-launch",
            "Keyboard shortcut",
            theme,
            |page: &mut Self| &mut page.selects.launch,
        )
        .options(options, current.map_or(0, |slot| slot + 1))
        .menu_width(300.0)
        .heading("Run it with a shortcut")
        .on_select(move |page, ix, _, cx| {
            let slot = ix.checked_sub(1);
            crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |s| {
                s.launches.assign(&id, &name, slot);
            });
            if let Some(slot) = slot
                && crate::settings::current(cx)
                    .keymap
                    .get(ShortcutId::Launch(slot))
                    .is_empty()
            {
                page.notice = Some(format!(
                    "It’s on Launch {}. Record its keys in Settings → Shortcuts → Saved launches.",
                    slot + 1
                ));
            }
            cx.notify();
        })
        .render(&self.selects.launch, cx);
        Some(select.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::UiSettings;
    use crate::settings::shortcuts::conflict_owner as shortcuts_conflict_owner;

    #[test]
    fn slots_read_leniently_and_keep_nine() {
        let slots: LaunchSlots = serde_json::from_value(serde_json::json!([
            { "automationId": "aut_a", "name": "Fix CI" },
            42,
            "nonsense",
            { "automationId": "aut_b" }
        ]))
        .unwrap();
        assert_eq!(slots.0.len(), LAUNCH_SLOTS);
        assert_eq!(slots.get(0).unwrap().automation_id, "aut_a");
        assert_eq!(slots.get(1), None, "a malformed entry is an empty slot");
        assert_eq!(slots.get(3).unwrap().automation_id, "aut_b");
        let none: LaunchSlots = serde_json::from_value(serde_json::json!({"x": 1})).unwrap();
        assert_eq!(none, LaunchSlots::default());
        let long: LaunchSlots =
            serde_json::from_value(serde_json::json!(vec![serde_json::json!({}); 20])).unwrap();
        assert_eq!(long.0.len(), LAUNCH_SLOTS);
    }

    #[test]
    fn a_bad_launches_entry_keeps_the_other_settings() {
        let settings: UiSettings = serde_json::from_value(serde_json::json!({
            "launches": "not a list",
            "keymap": { "toggleSidebar": "mod-alt-b", "launch": ["mod-alt-1"] }
        }))
        .unwrap();
        assert_eq!(settings.keymap.toggle_sidebar, "mod-alt-b");
        assert_eq!(settings.launches, LaunchSlots::default());
        assert_eq!(settings.keymap.get(ShortcutId::Launch(0)), "mod-alt-1");
        assert_eq!(settings.keymap.get(ShortcutId::Launch(5)), "");
    }

    #[test]
    fn an_automation_is_on_one_slot_at_most() {
        let mut slots = LaunchSlots::default();
        slots.assign("aut_a", "Fix CI", Some(2));
        assert_eq!(slots.slot_of("aut_a"), Some(2));
        slots.assign("aut_a", "Fix CI", Some(4));
        assert_eq!(slots.slot_of("aut_a"), Some(4));
        assert_eq!(slots.get(2), None);
        slots.assign("aut_b", "Review", Some(4));
        assert_eq!(
            slots.slot_of("aut_a"),
            None,
            "the slot's old automation goes"
        );
        assert!(slots.rename("aut_b", "Review my PRs"));
        assert!(!slots.rename("aut_b", "Review my PRs"));
        assert_eq!(slots.get(4).unwrap().name, "Review my PRs");
        slots.assign("aut_b", "", None);
        assert_eq!(slots, LaunchSlots::default());
    }

    #[test]
    fn launch_keys_round_trip_and_start_unbound() {
        let mut keymap = KeymapConfig::default();
        for slot in 0..LAUNCH_SLOTS {
            assert_eq!(keymap.get(ShortcutId::Launch(slot)), "");
        }
        assert_eq!(ShortcutId::Launch(0).default_combo(), "");
        assert_eq!(ShortcutId::Launch(9).label(), "");
        keymap.set(ShortcutId::Launch(3), "mod-alt-4".into());
        assert_eq!(keymap.launch.len(), 4);
        keymap.set(ShortcutId::Launch(12), "mod-alt-x".into());
        assert_eq!(keymap.launch.len(), 4, "past the last slot sets nothing");
        let back: KeymapConfig =
            serde_json::from_value(serde_json::to_value(&keymap).unwrap()).unwrap();
        assert_eq!(back.get(ShortcutId::Launch(3)), "mod-alt-4");
        keymap.reset(ShortcutId::Launch(3));
        assert_eq!(keymap.get(ShortcutId::Launch(3)), "");
        // Older files without the field.
        let old: KeymapConfig = serde_json::from_str(r#"{"toggleSidebar":"mod-b"}"#).unwrap();
        assert_eq!(old.get(ShortcutId::Launch(0)), "");
        // No default takes anything another shortcut has.
        assert!(bindings(&KeymapConfig::default()).is_empty());
    }

    #[test]
    fn a_launch_cant_take_anothers_keys() {
        let mut keymap = KeymapConfig::default();
        assert_eq!(
            shortcuts_conflict_owner(&keymap, ShortcutId::Launch(0), "mod-1"),
            Some(ShortcutId::JumpSession(0))
        );
        keymap.set(ShortcutId::Launch(0), "mod-alt-1".into());
        assert_eq!(
            shortcuts_conflict_owner(&keymap, ShortcutId::Launch(1), "mod-alt-1"),
            Some(ShortcutId::Launch(0))
        );
        assert_eq!(
            shortcuts_conflict_owner(&keymap, ShortcutId::NewSession, "mod-alt-1"),
            Some(ShortcutId::Launch(0))
        );
        // Unbound slots don't collide with each other.
        assert_eq!(
            shortcuts_conflict_owner(&keymap, ShortcutId::Launch(2), "mod-alt-3"),
            None
        );
    }

    #[test]
    fn what_a_launch_says() {
        let run = |status: RunStatus, chat: Option<&str>| AutomationRun {
            id: "r".into(),
            automation_id: "a".into(),
            trigger: halterio_proto::automations::RunTrigger {
                kind: halterio_proto::automations::TriggerKind::Manual,
                event_id: None,
                scheduled_for: None,
                fired_at: chrono::Utc::now(),
                catch_up: false,
                label: "Shortcut".into(),
            },
            status,
            skip_reason: Some(halterio_proto::automations::SkipReason::RateLimited),
            outcome: None,
            summary: None,
            error: None,
            chat_id: chat.map(str::to_string),
            branch: None,
            diff_stat: None,
            notes: Vec::new(),
            read: false,
            archived: false,
            created_at: chrono::Utc::now(),
            started_at: None,
            finished_at: None,
        };
        assert_eq!(
            outcome("Fix CI", Some(&run(RunStatus::Running, Some("chat-1")))),
            Launched::Session("chat-1".into())
        );
        assert_eq!(
            outcome("Fix CI", Some(&run(RunStatus::Queued, None))),
            Launched::Notice("“Fix CI” is queued: it starts when a slot frees up.".into())
        );
        assert_eq!(
            outcome("Fix CI", Some(&run(RunStatus::Skipped, None))),
            Launched::Notice("“Fix CI” didn’t start. Skipped: hit the hourly run limit.".into())
        );
        // A run that failed to start is an error, and its half-made session
        // isn't opened.
        let mut failed = run(RunStatus::Failed, Some("chat-2"));
        failed.error = Some("The session to message was archived".into());
        let Launched::Failed(message) = outcome("Fix CI", Some(&failed)) else {
            panic!("a failed run is an error");
        };
        assert!(message.starts_with("Couldn’t start “Fix CI”"), "{message}");
        assert!(message.contains("archived"), "{message}");
        assert_eq!(
            outcome("Fix CI", Some(&run(RunStatus::TimedOut, None))),
            Launched::Failed("Couldn’t start “Fix CI”.".into())
        );
    }

    struct Host {
        focus: gpui::FocusHandle,
        launched: Vec<usize>,
    }

    impl gpui::Render for Host {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{InteractiveElement as _, div};
            div().track_focus(&self.focus).on_action(
                cx.listener(|this, launch: &LaunchAutomation, _, _| this.launched.push(launch.0)),
            )
        }
    }

    #[gpui::test]
    fn recorded_keys_dispatch_their_slot(cx: &mut gpui::TestAppContext) {
        let mut keymap = KeymapConfig::default();
        keymap.set(ShortcutId::Launch(2), "mod-alt-3".into());
        keymap.set(ShortcutId::Launch(7), "not a key-".into());
        cx.update(|cx| bind_keys(cx, &keymap));
        let host = cx.add_window(|_, cx| Host {
            focus: cx.focus_handle(),
            launched: Vec::new(),
        });
        host.update(cx, |host, window, cx| window.focus(&host.focus, cx))
            .unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes(host.into(), &platform_combo("mod-alt-3"));
        // A slot without keys binds nothing: the jump on mod-1 isn't taken.
        cx.simulate_keystrokes(host.into(), &platform_combo("mod-1"));
        host.update(cx, |host, _, _| assert_eq!(host.launched, vec![2]))
            .unwrap();
    }
}
