//! Which device's automations the page shows (automations.md §4.12, "On a
//! Cloud computer"): this one, or one of the person's Cloud computers.
//!
//! Without a Cloud computer there is nothing to pick and the page is as it
//! always was. With one, a small select next to the title switches every
//! call the page makes to that computer's engine (`targetDeviceId`), with
//! `wakeCloudComputer` so opening the page or "Run now" starts a stopped
//! computer, as the composer's agent list does.

use gpui::{Context, IntoElement as _, ParentElement as _, Styled as _, px};
use halterio_proto::HarnessId;
use halterio_proto::cloud_chats::WAKE_CLOUD_COMPUTER_PARAM;

use super::AutomationsPage;
use crate::icons;
use crate::settings::accounts::AccountsSnapshotCache;
use crate::settings::widgets;
use crate::theme::Theme;

/// `params` sent to `target` (a Cloud computer's device id), or unchanged
/// for this device. Pure.
pub(super) fn with_target(
    mut params: serde_json::Value,
    target: Option<&str>,
) -> serde_json::Value {
    let Some(target) = target else {
        return params;
    };
    if !params.is_object() {
        params = serde_json::json!({});
    }
    if let Some(map) = params.as_object_mut() {
        map.insert("targetDeviceId".into(), target.into());
        map.insert(WAKE_CLOUD_COMPUTER_PARAM.into(), true.into());
    }
    params
}

/// Drop `wakeCloudComputer` from `params`: the watch's reconnects after the
/// computer has answered once must not start it again. Pure.
pub(super) fn stop_waking(params: &mut serde_json::Value) {
    if let Some(map) = params.as_object_mut() {
        map.remove(WAKE_CLOUD_COMPUTER_PARAM);
    }
}

/// The select's rows: this device first, then each Cloud computer by name.
/// Empty (no select) without a Cloud computer. Pure.
pub(super) fn choices(
    this_device: &str,
    computers: Vec<(String, String)>,
) -> Vec<(Option<String>, String)> {
    if computers.is_empty() {
        return Vec::new();
    }
    let single = computers.len() == 1;
    std::iter::once((None, this_device.to_string()))
        .chain(computers.into_iter().map(|(id, name)| {
            // One computer reads as what it is; several by their names.
            let label = if single {
                "Cloud computer".to_string()
            } else {
                name
            };
            (Some(id), label)
        }))
        .collect()
}

impl AutomationsPage {
    /// The page's device choices (see [`choices`]).
    pub(super) fn device_choices(&self, cx: &Context<Self>) -> Vec<(Option<String>, String)> {
        let state = self.state.read(cx);
        let computers = if state.cloud_offered() || self.fixture {
            state.cloud_computer_rows()
        } else {
            Vec::new()
        };
        choices(crate::pickers::run_on::this_machine_label(), computers)
    }

    /// The page shows a Cloud computer that is asleep and hasn't answered
    /// yet: "Waking…", not an error.
    pub(super) fn waking(&self, cx: &Context<Self>) -> bool {
        self.target.as_deref().is_some_and(|id| {
            self.snapshot.is_none() && !self.state.read(cx).cloud_computer_awake(id)
        })
    }

    /// Show `target`'s automations (`None`: this device's).
    pub(super) fn set_target(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        if self.target == target {
            return;
        }
        self.target = target;
        self.target_task = None;
        self.target_error = None;
        self.snapshot = if self.target.is_none() {
            self.local.clone()
        } else {
            None
        };
        self.unsupported = false;
        self.view = super::View::Overview;
        self.tab = super::Tab::Yours;
        self.draft = None;
        self.runs.clear();
        self.runs_for = None;
        self.memory_for = None;
        // Agents, models and Linear are the device's own.
        self.models.clear();
        self.models_loading = None;
        self.models_accounts = None;
        self.models_task = None;
        self.linear = None;
        self.linear_loading = false;
        self.linear_waiting = false;
        self.linear_task = None;
        self.error = None;
        self.notice = None;
        self.reset_menus();
        self.scroll.reset();
        if self.target.is_some() {
            self.watch_target(cx);
        }
        cx.notify();
    }

    /// The accounts in use on the page's computer; `None` while unknown.
    pub(super) fn accounts_in_use(&self, cx: &Context<Self>) -> Option<Vec<(HarnessId, String)>> {
        let snapshot = cx
            .try_global::<AccountsSnapshotCache>()?
            .0
            .get(&self.target)?;
        Some(
            snapshot
                .accounts
                .iter()
                .filter(|account| account.active)
                .map(|account| (account.harness, account.id.clone()))
                .collect(),
        )
    }

    /// Automations run on the account in use, so another one there has
    /// another model list (DAN-119): load it again.
    pub(super) fn follow_accounts(&mut self, cx: &mut Context<Self>) {
        let Some(now) = self.accounts_in_use(cx) else {
            return;
        };
        let before = self.models_accounts.replace(now.clone());
        if before.is_some_and(|before| before != now) && !self.fixture {
            self.models.clear();
            self.models_loading = None;
            self.models_task = None;
            cx.notify();
        }
    }

    /// The select next to the title, or nothing without a Cloud computer.
    pub(super) fn render_device_select(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let choices = self.device_choices(cx);
        if choices.is_empty() {
            return None;
        }
        let selected = choices
            .iter()
            .position(|(id, _)| *id == self.target)
            .unwrap_or(0);
        let ids: Vec<Option<String>> = choices.iter().map(|(id, _)| id.clone()).collect();
        let tint = theme.text_muted;
        Some(
            widgets::select("automations-device", "Device", theme, |p: &mut Self| {
                &mut p.device_select
            })
            .options(
                choices.into_iter().map(move |(id, label)| {
                    let glyph = if id.is_some() {
                        icons::CLOUD
                    } else {
                        icons::LAPTOP
                    };
                    widgets::SelectOption::new(label).leading(move || {
                        icons::icon(glyph)
                            .size(px(14.0))
                            .text_color(tint)
                            .into_any_element()
                    })
                }),
                selected,
            )
            .menu_width(220.0)
            .open_rightward()
            .on_select(move |page, ix, _, cx| {
                if let Some(id) = ids.get(ix).cloned() {
                    page.set_target(id, cx);
                }
            })
            .render(&self.device_select, cx)
            .into_any_element(),
        )
    }

    /// The title row's left side: "Automations" and, with a Cloud computer,
    /// the device select.
    pub(super) fn render_title(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        gpui::div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(widgets::page_header(theme, "Automations", None))
            .children(self.render_device_select(theme, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_to_a_cloud_computer_name_it_and_may_wake_it() {
        let params = serde_json::json!({ "id": "a1" });
        assert_eq!(with_target(params.clone(), None), params);
        assert_eq!(
            with_target(params, Some("cc-dev")),
            serde_json::json!({ "id": "a1", "targetDeviceId": "cc-dev", "wakeCloudComputer": true })
        );
        assert_eq!(
            with_target(serde_json::Value::Null, Some("cc-dev")),
            serde_json::json!({ "targetDeviceId": "cc-dev", "wakeCloudComputer": true })
        );
    }

    #[test]
    fn the_watch_stops_waking_once_the_computer_has_answered() {
        // A reconnect after the edge put the computer to sleep still names
        // it, but must not start it again.
        let mut params = with_target(serde_json::json!({}), Some("cc-dev"));
        stop_waking(&mut params);
        assert_eq!(params, serde_json::json!({ "targetDeviceId": "cc-dev" }));
    }

    #[test]
    fn the_device_select_shows_only_with_a_cloud_computer() {
        assert!(choices("This Mac", Vec::new()).is_empty());
        assert_eq!(
            choices("This Mac", vec![("d1".into(), "Cloud computer".into())]),
            vec![
                (None, "This Mac".to_string()),
                (Some("d1".to_string()), "Cloud computer".to_string()),
            ]
        );
        assert_eq!(
            choices(
                "This Mac",
                vec![
                    ("d1".into(), "Cloud computer".into()),
                    ("d2".into(), "Cloud computer 2".into()),
                ]
            )
            .into_iter()
            .map(|(_, label)| label)
            .collect::<Vec<_>>(),
            vec!["This Mac", "Cloud computer", "Cloud computer 2"]
        );
    }

    fn page_with_cloud_computer(
        cx: &mut gpui::TestAppContext,
        computer: bool,
    ) -> gpui::Entity<AutomationsPage> {
        use gpui::AppContext as _;
        let state = cx.new(|_| {
            let mut s = crate::state::AppState::new();
            s.local_device_id = Some("local".into());
            let space = |id: &str, device: &str| {
                serde_json::from_value(serde_json::json!({
                    "id": id,
                    "deviceId": device,
                    "path": format!("/p/{id}"),
                    "createdAt": "2026-11-01T00:00:00Z",
                }))
                .unwrap()
            };
            s.spaces = vec![space("mine", "local"), space("clone", "cc-dev")];
            if computer {
                s.cloud_computer_devices
                    .insert("cc-dev".into(), "Cloud computer".into());
            }
            s
        });
        let local = halterio_proto::automations::AutomationsSnapshot {
            chats: [("chat-local".to_string(), "a1".to_string())].into(),
            ..Default::default()
        };
        cx.new(|cx| AutomationsPage::fixture(state, local, Vec::new(), cx))
    }

    #[gpui::test]
    fn without_a_cloud_computer_the_page_has_no_device_select(cx: &mut gpui::TestAppContext) {
        let page = page_with_cloud_computer(cx, false);
        page.update(cx, |page, cx| {
            assert!(page.device_choices(cx).is_empty());
            page.open_new(None, cx);
            let draft = page.draft.as_ref().unwrap();
            assert_eq!(draft.base.project_id, "mine");
        });
    }

    #[gpui::test]
    fn picking_the_cloud_computer_switches_the_page_to_it(cx: &mut gpui::TestAppContext) {
        let page = page_with_cloud_computer(cx, true);
        page.update(cx, |page, cx| {
            assert_eq!(page.device_choices(cx).len(), 2);
            page.set_target(Some("cc-dev".into()), cx);
            // Its snapshot comes from its engine; until then the page waits
            // (asleep: not in the devices list).
            assert!(page.snapshot.is_none());
            assert!(page.waking(cx));
            assert_eq!(
                page.params(serde_json::json!({ "id": "a1" }))["targetDeviceId"],
                "cc-dev"
            );
            // Templates and new automations go to the computer's clones.
            page.open_new(None, cx);
            assert_eq!(page.draft.as_ref().unwrap().base.project_id, "clone");

            // This device's snapshot still feeds the sidebar; the
            // computer's adds to it once it arrives.
            let remote = halterio_proto::automations::AutomationsSnapshot {
                chats: [("chat-cloud".to_string(), "a2".to_string())].into(),
                ..Default::default()
            };
            page.apply(Some("cc-dev".into()), remote, cx);
            assert!(!page.waking(cx));
            assert!(page.is_automation_chat("chat-local"));
            assert!(page.is_automation_chat("chat-cloud"));
            // A late frame from this device doesn't replace what's shown.
            page.apply(None, Default::default(), cx);
            assert!(
                page.snapshot
                    .as_ref()
                    .unwrap()
                    .chats
                    .contains_key("chat-cloud")
            );

            // Back to this device: its own snapshot at once, no waiting.
            page.set_target(None, cx);
            assert!(page.snapshot.is_some());
            assert!(
                page.params(serde_json::json!({}))
                    .get("targetDeviceId")
                    .is_none()
            );
            page.open_new(None, cx);
            assert_eq!(page.draft.as_ref().unwrap().base.project_id, "mine");
        });
    }

    /// The list open before a switch is the last account's, also when that
    /// switch is the first change to the accounts the page sees.
    #[gpui::test]
    fn another_account_in_use_drops_the_loaded_models(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        let accounts = |in_use: &str, cx: &mut gpui::App| {
            let account = |id: &str| {
                serde_json::json!({
                    "id": id, "harness": "codex", "email": format!("{id}@example.com"),
                    "planLabel": null, "active": id == in_use, "switchable": true,
                })
            };
            let snapshot = serde_json::from_value(serde_json::json!({
                "accounts": [account("own"), account("work")], "warnings": [],
            }))
            .unwrap();
            cx.default_global::<AccountsSnapshotCache>()
                .0
                .insert(None, snapshot);
        };
        let runtime = crate::pull_request_test_support::runtime();
        let _guard = runtime.enter();
        let rpc = crate::pull_request_test_support::ScriptedRpc::new(|_, _| async {
            Ok(halterio_rpc::RpcReply::Value(
                serde_json::json!([{"id": "m", "label": "M"}]),
            ))
        });
        let client = rpc.client();
        cx.update(|cx| accounts("own", cx));
        let page = cx.update(|cx| {
            let state = cx.new(|_| {
                let mut state = crate::state::AppState::new();
                state.set_test_engine(crate::state::EngineHandle::from_test_client(client));
                state
            });
            cx.new(|cx| AutomationsPage::new(state, cx))
        });
        page.update(cx, |page, cx| page.ensure_models(HarnessId::Codex, cx));
        rpc.settle(cx, &runtime, |cx| {
            page.read_with(cx, |page, _| page.models.contains_key(&HarnessId::Codex))
        });
        cx.update(|cx| accounts("work", cx));
        cx.run_until_parked();
        page.read_with(cx, |page, _| assert!(page.models.is_empty()));
    }
}
