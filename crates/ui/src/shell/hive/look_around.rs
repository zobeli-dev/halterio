//! "Look around on weekday mornings…" in a bug's menu (H14): one click saves
//! a timer on the bug's computer that asks the bug, weekdays at 09:00, to
//! have one read-only crew session look over its projects and list at most
//! three suggestions under New. Nothing exists until the person clicks; the
//! Schedule block (H8) then shows it with its switch, which turns it off.
//!
//! The item shows where the Schedule block can add a timer (the bug is on
//! this computer or a Cloud computer, with a project) and its timers are
//! known to hold no look-around yet.

use super::schedule::Host;
use super::*;
use halterio_proto::HarnessId;
use halterio_proto::automations::{Automation, AutomationsSnapshot};
use halterio_proto::hive::{has_look_around, look_around_automation};

/// The menu item.
pub(super) const LOOK_AROUND_LABEL: &str = "Look around on weekday mornings…";
/// Its [`in_flight_key`] while its save is on its way.
const LOOK_AROUND: &str = "look-around";

/// What the menu item saves for `chat`, or why it doesn't show: `None` when
/// the bug's timers aren't known here, or one already looks around.
pub(super) fn look_around_for(
    chat: &halterio_proto::Chat,
    name: &str,
    host: &Host,
    snapshot: Option<&AutomationsSnapshot>,
    tz: &str,
) -> Option<Automation> {
    if !host.page_can_show() || has_look_around(snapshot?, &chat.id) {
        return None;
    }
    let project = chat.space_id.as_deref()?;
    let harness = chat
        .config
        .as_ref()
        .map_or(HarnessId::ClaudeCode, |config| config.harness);
    Some(look_around_automation(name, &chat.id, project, harness, tz))
}

impl Shell {
    /// The bug's look-around timer as the menu would save it, when the item
    /// shows ([`look_around_for`]).
    pub(super) fn look_around_offer(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<(Host, Automation)> {
        if self
            .hive
            .in_flight
            .contains(&in_flight_key(LOOK_AROUND, chat_id))
        {
            return None;
        }
        let chat = self
            .state
            .read(cx)
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .cloned()?;
        let host = Host::of(self.state.read(cx), &chat);
        // The timers the Schedule block shows: read from the bug's computer,
        // else this computer's own, which the Automations page streams.
        let snapshot = match self
            .hive
            .overview
            .timers
            .get(chat_id)
            .and_then(|timers| timers.remote.clone())
        {
            Some(snapshot) => Some(snapshot),
            None if host == Host::Here && self.state.read(cx).engine().is_some() => self
                .automations_page(cx)
                .read(cx)
                .local_snapshot()
                .cloned(),
            None => None,
        };
        let automation = look_around_for(
            &chat,
            &bug_name(&chat),
            &host,
            snapshot.as_ref(),
            &crate::automations::local_tz(),
        )?;
        Some((host, automation))
    }

    /// Save the look-around timer on the bug's computer.
    pub(super) fn add_look_around(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let Some((host, automation)) = self.look_around_offer(&chat_id, cx) else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            crate::toast::error(cx, message);
            return;
        };
        let name = self
            .state
            .read(cx)
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .map(bug_name)
            .unwrap_or_default();
        let mut params =
            serde_json::json!({ "automation": automation, "confirmFullAccess": false });
        if let Some(target) = host.engine() {
            params["targetDeviceId"] = target.into();
            // Adding it does something: a stopped Cloud computer starts.
            params[halterio_proto::cloud_chats::WAKE_CLOUD_COMPUTER_PARAM] = true.into();
        }
        let key = in_flight_key(LOOK_AROUND, &chat_id);
        self.hive.in_flight.insert(key.clone());
        #[cfg(test)]
        self.hive.look_around_requests.push(params.clone());
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<Automation>(methods::SAVE_AUTOMATION, params)
                .await;
            this.update(cx, |shell, cx| {
                shell.hive.in_flight.remove(&key);
                match result {
                    Ok(saved) => {
                        if let Some(timers) = shell.hive.overview.timers.get_mut(&chat_id) {
                            // The menu decides from this snapshot, which is
                            // read again only while the Overview is drawn:
                            // put the new timer in now, so the item hides
                            // and a second click can't save a second one.
                            if let Some(snapshot) = timers.remote.as_mut()
                                && !snapshot
                                    .automations
                                    .iter()
                                    .any(|view| view.automation.id == saved.id)
                            {
                                snapshot.automations.push(
                                    halterio_proto::automations::AutomationView {
                                        automation: saved,
                                        next_run_at: None,
                                        last_run: None,
                                        activity: Vec::new(),
                                        error: None,
                                        consecutive_failures: 0,
                                        running: 0,
                                        queued: 0,
                                        project_name: None,
                                        stopped: None,
                                        webhook_calls: Vec::new(),
                                        unheld: None,
                                    },
                                );
                            }
                            // The Schedule block reads the bug's computer again.
                            if host != Host::Here {
                                timers.read_at = None;
                            }
                        }
                        crate::toast::success(
                            cx,
                            format!("{name} will look around on weekday mornings"),
                        );
                    }
                    Err(error) => crate::toast::error(
                        cx,
                        crate::user_error::rpc("add the look-around timer", &error),
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::automations::AutomationsSnapshot;

    fn chat(id: &str) -> halterio_proto::Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": "Checkout", "deviceId": "local", "spaceId": "web",
            "archived": false, "createdAt": "2026-11-24T00:00:00Z",
            "config": { "harness": "codex", "model": null, "reasoning": null,
                "sandbox": "workspace-write" },
        }))
        .unwrap()
    }

    fn snapshot_with(automations: Vec<Automation>) -> AutomationsSnapshot {
        AutomationsSnapshot {
            automations: automations
                .into_iter()
                .map(|automation| halterio_proto::automations::AutomationView {
                    automation,
                    next_run_at: None,
                    last_run: None,
                    activity: Vec::new(),
                    error: None,
                    consecutive_failures: 0,
                    running: 0,
                    queued: 0,
                    project_name: None,
                    stopped: None,
                    webhook_calls: Vec::new(),
                    unheld: None,
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn the_item_saves_a_look_around_once_and_only_where_it_can() {
        let bug = chat("b");
        let empty = snapshot_with(Vec::new());
        let made = look_around_for(&bug, "Checkout", &Host::Here, Some(&empty), "Europe/Zurich")
            .expect("offered");
        assert_eq!(made.name, "Checkout: look around");
        assert_eq!(made.action.chat.as_deref(), Some("b"));
        assert_eq!(made.project_id, "web");
        assert_eq!(made.action.harness, HarnessId::Codex, "the bug's own agent");
        assert!(halterio_proto::hive::is_look_around(&made.action.prompt));
        let halterio_proto::automations::Trigger::Schedule(schedule) = &made.triggers[0] else {
            panic!("a schedule");
        };
        assert_eq!(schedule.tz, "Europe/Zurich");
        assert_eq!(schedule.time.as_deref(), Some("09:00"));

        // Already there: hidden. Timers not known: hidden.
        let mut saved = made.clone();
        saved.id = "aut_1".into();
        let there = snapshot_with(vec![saved]);
        assert!(look_around_for(&bug, "Checkout", &Host::Here, Some(&there), "UTC").is_none());
        assert!(look_around_for(&bug, "Checkout", &Host::Here, None, "UTC").is_none());
        // Another bug's look-around doesn't count.
        assert!(look_around_for(&chat("c"), "Tax", &Host::Here, Some(&there), "UTC").is_some());
        // A Cloud computer can; a computer the page can't reach can't.
        assert!(
            look_around_for(&bug, "Checkout", &Host::Cloud("cc".into()), Some(&empty), "UTC")
                .is_some()
        );
        assert!(
            look_around_for(&bug, "Checkout", &Host::Other("x".into()), Some(&empty), "UTC")
                .is_none()
        );
        // No project: nothing to run it in.
        let mut loose = chat("b");
        loose.space_id = None;
        assert!(look_around_for(&loose, "Checkout", &Host::Here, Some(&empty), "UTC").is_none());
    }

    /// While the save is on its way (a stopped Cloud computer takes up to
    /// 90 s to start) the item is gone and a second click saves nothing.
    #[gpui::test]
    fn a_second_click_while_the_first_saves_adds_no_second_timer(
        cx: &mut gpui::TestAppContext,
    ) {
        // RpcClient::new spawns its reader on tokio.
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let window = super::super::tests::shell(cx, &dir);
        // An engine that never answers.
        let (out, _server_in) = tokio::sync::mpsc::channel::<String>(16);
        let (_server_out, inbound) = tokio::sync::mpsc::channel::<String>(16);
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.set_test_engine(crate::state::EngineHandle::from_test_client(
                        halterio_rpc::RpcClient::new(out, inbound),
                    ));
                });
                shell.fixture_hive_timers("b".into(), snapshot_with(Vec::new()), cx);
                assert!(shell.look_around_offer("b", cx).is_some(), "offered");
                shell.run_hive_action(HiveAction::LookAround("b".into()), cx);
                assert!(shell.look_around_offer("b", cx).is_none(), "gone while it saves");
                shell.run_hive_action(HiveAction::LookAround("b".into()), cx);
                assert_eq!(shell.hive.look_around_requests.len(), 1);
            })
            .unwrap();
    }
}
