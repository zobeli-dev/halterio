use std::sync::{Arc, Mutex};

use super::*;
use crate::pull_request_test_support::{ScriptedRpc, runtime};
use crate::state::AppState;
use halterio_proto::{CloudComputer, CloudComputers, CloudStatus};
use serde_json::{Value, json};

const MANY: &str = "9 machines are running in your Boat account. Boat bills you for each one.";

fn computers(set: Option<CloudUse>, count: usize, limit: u32) -> CloudComputers {
    CloudComputers {
        computers: (0..count)
            .map(|n| CloudComputer {
                id: format!("cc-{n}"),
                name: format!("Cloud computer {n}"),
                state: "stopped".into(),
                machine: "default".into(),
                ..Default::default()
            })
            .collect(),
        limit,
        r#use: set,
        available: true,
        ..Default::default()
    }
}

struct Rig<'a> {
    page: Entity<CloudPage>,
    state: Entity<AppState>,
    cx: &'a mut gpui::VisualTestContext,
}

impl Rig<'_> {
    fn draw(&mut self) {
        self.cx.update(|window, cx| window.draw(cx).clear());
    }

    fn shows(&mut self, selector: &'static str) -> bool {
        self.draw();
        self.cx.debug_bounds(selector).is_some()
    }

    fn click(&mut self, selector: &'static str) {
        self.draw();
        let bounds = self.cx.debug_bounds(selector).expect(selector);
        self.cx
            .simulate_click(bounds.center(), gpui::Modifiers::default());
        self.cx.run_until_parked();
        self.draw();
    }

    fn show(&mut self, list: CloudComputers) {
        self.state.update(self.cx, |state, cx| {
            state.set_cloud_use(list.r#use.clone(), cx)
        });
        self.page.update(self.cx, |page, cx| {
            page.computers = Some(list);
            cx.notify();
        });
        self.draw();
    }

    fn typed(&mut self) -> String {
        self.page.read_with(self.cx, |page, cx| {
            page.agent_use.most.read(cx).text().to_string()
        })
    }
}

fn rig(cx: &mut gpui::TestAppContext) -> (tempfile::TempDir, Rig<'_>) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
        halterio_editor::init(cx);
        cx.set_global(Theme::default());
    });
    let state = cx.new(|_| AppState::new());
    let (page, cx) = cx.add_window_view(|_, cx| CloudPage::new(state.clone(), cx));
    cx.simulate_resize(gpui::size(px(900.0), px(1600.0)));
    (dir, Rig { page, state, cx })
}

#[test]
fn choices_read_like_the_web_apps() {
    use CloudUseField::*;
    assert_eq!(choice_text(WarnAt, Some(8)), "From 8 machines");
    assert_eq!(choice_text(WarnAt, Some(1)), "From 1 machine");
    assert_eq!(
        choice_text(ComputerIdleMinutes, Some(30)),
        "After 30 minutes"
    );
    assert_eq!(choice_text(SandboxIdleMinutes, Some(60)), "After 1 hour");
    assert_eq!(
        choice_text(SandboxIdleMinutes, Some(90)),
        "After 1 hour 30 minutes"
    );
    assert_eq!(choice_text(DeleteStoppedDays, Some(7)), "After 7 days");
    assert_eq!(choice_text(DeleteStoppedDays, None), "Never");

    // The defaults are among them, "Never" is last, and a number set in
    // another app has its place.
    for field in [
        WarnAt,
        ComputerIdleMinutes,
        SandboxIdleMinutes,
        DeleteStoppedDays,
    ] {
        let default = CloudUse::default().get(field);
        let all = choices(field, default);
        assert!(all.contains(&default), "{field:?}");
        assert_eq!(all.last(), Some(&None));
        assert!(all.iter().flatten().all(|n| field.allows(*n)), "{field:?}");
    }
    assert_eq!(choices(SandboxIdleMinutes, Some(45))[3], Some(45));

    assert_eq!(parse_maximum(" 12 "), Some(12));
    for bad in ["", "0", "1001", "-1", "4.5", "four"] {
        assert_eq!(parse_maximum(bad), None, "{bad}");
    }
}

#[gpui::test]
fn an_older_edge_has_no_section_and_keeps_its_limit(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    rig.show(computers(None, 2, 2));
    assert!(!rig.shows("cloud-use-most"));
    let full = |list: &CloudComputers| list.is_full();
    assert!(full(&computers(None, 2, 2)));

    // The limit of an edge with the setting is for older apps.
    rig.show(computers(Some(CloudUse::default()), 2, 1000));
    for selector in [
        "cloud-use-most",
        "cloud-use-warnAt",
        "cloud-use-computerIdleMinutes",
        "cloud-use-sandboxIdleMinutes",
        "cloud-use-deleteStoppedDays",
    ] {
        assert!(rig.shows(selector), "{selector}");
    }
    assert!(!full(&computers(Some(CloudUse::default()), 5, 4)));
}

#[gpui::test]
fn a_warning_is_a_line_under_add_and_stops_nothing(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    rig.show(computers(Some(CloudUse::default()), 1, 1000));
    assert!(!rig.shows("cloud-many-running"));
    let set = CloudUse {
        running: Some(9),
        warning: Some(MANY.into()),
        ..Default::default()
    };
    rig.show(computers(Some(set), 1, 1000));
    assert!(rig.shows("cloud-many-running"));
    rig.page
        .read_with(rig.cx, |page, cx| assert_eq!(page.add_refusal(cx), None));
}

#[gpui::test]
fn sign_ins_are_offered_only_where_a_provider_has_some(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    rig.show(computers(Some(CloudUse::default()), 1, 1000));
    assert!(!rig.shows("cloud-use-sign-ins"));
    rig.show(computers(
        Some(CloudUse {
            provider_sign_ins: Some(true),
            ..Default::default()
        }),
        1,
        1000,
    ));
    assert!(rig.shows("cloud-use-sign-ins"));
}

#[test]
fn sign_ins_are_named_by_their_provider() {
    let connection = |provider: &str| json!({"id": provider, "provider": provider, "kind": "key", "status": "connected"});
    let list = |connected: &[&str]| -> CloudProviders {
        serde_json::from_value(json!({
            "providers": [
                {"id": "boat", "name": "Boat", "agentsUrl": "https://boat.example", "agentsHint": "Under Personal."},
                {"id": "tug", "name": "Tug", "agentsUrl": "https://tug.example"},
                {"id": "sprites", "name": "Sprites"},
            ],
            "connections": connected.iter().map(|id| connection(id)).collect::<Vec<_>>(),
            "defaults": {},
        }))
        .unwrap()
    };
    let one = SignInWords::of(Some(&list(&["sprites", "boat"])));
    assert_eq!(one.title, "Start Cloud computers with my Boat sign-ins");
    assert!(one.on.contains("from Boat.") && one.on.ends_with("Under Personal."));
    let two = SignInWords::of(Some(&list(&["boat", "tug"])));
    assert_eq!(
        two.title,
        "Start Cloud computers with my cloud provider sign-ins"
    );
    assert!(!two.on.contains("Under Personal"));
    assert!(SignInWords::of(None).off.contains("cloud provider account"));
}

/// The setting at a pretend edge: what is sent, what comes back, and what an
/// edge's no does.
#[gpui::test]
fn a_change_is_shown_at_once_and_put_back_when_the_edge_says_no(cx: &mut gpui::TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (_dir, mut rig) = rig(cx);
    let kept = Arc::new(Mutex::new(json!({
        "maxRunning": null, "warnAt": 8, "computerIdleMinutes": 30,
        "sandboxIdleMinutes": 15, "deleteStoppedDays": 7, "providerSignIns": true, "running": 3,
    })));
    let sent: Arc<Mutex<Vec<Value>>> = Arc::default();
    let rpc = ScriptedRpc::new({
        let (kept, sent) = (kept.clone(), sent.clone());
        move |method, params| {
            let (kept, sent) = (kept.clone(), sent.clone());
            async move {
                match method.as_str() {
                    methods::CLOUD_STATUS => halterio_rpc::RpcReply::value(&json!({
                        "state": "ready", "available": true, "use": *kept.lock().unwrap(),
                    })),
                    methods::SET_CLOUD_USE => {
                        sent.lock().unwrap().push(params.clone());
                        if params["warnAt"] == 2 {
                            return Err(halterio_rpc::RpcError::Failed("try again".into()));
                        }
                        let mut kept = kept.lock().unwrap();
                        for (key, value) in params.as_object().unwrap() {
                            kept[key] = value.clone();
                        }
                        halterio_rpc::RpcReply::value(&*kept)
                    }
                    _ => Err(halterio_rpc::RpcError::Failed("not in this test".into())),
                }
            }
        }
    });
    rig.state.update(rig.cx, |state, cx| {
        state.set_test_engine(crate::state::EngineHandle::from_test_client(rpc.client()));
        state.set_cloud_status(
            CloudStatus {
                available: true,
                r#use: serde_json::from_value(kept.lock().unwrap().clone()).ok(),
                ..Default::default()
            },
            cx,
        );
    });
    rig.page.update(rig.cx, |page, cx| {
        page.computers = Some(computers(Some(CloudUse::default()), 0, 1000));
        cx.notify();
    });
    let idle = |page: &Entity<CloudPage>, cx: &mut gpui::TestAppContext| {
        page.read_with(cx, |page, _| {
            page.agent_use.task.is_none() && page.agent_use.unsaved.is_empty()
        })
    };

    // Two changes in a row: the second waits, and the last one is kept.
    let page = rig.page.clone();
    page.update(rig.cx, |page, cx| {
        page.save_use(CloudUseField::MaxRunning, Some(FIRST_MAXIMUM), cx);
        page.save_use(CloudUseField::MaxRunning, Some(6), cx);
        page.save_use(CloudUseField::SandboxIdleMinutes, None, cx);
        page.save_change(Change::SignIns(true), cx);
        page.save_change(Change::SignIns(false), cx);
        let shown = page.shown_use(cx).unwrap();
        assert_eq!(
            (shown.max_running, shown.sandbox_idle_minutes),
            (Some(6), None)
        );
        assert_eq!(shown.provider_sign_ins, Some(false));
    });
    rpc.settle(rig.cx, &runtime, |cx| idle(&page, cx));
    assert_eq!(
        *sent.lock().unwrap(),
        vec![
            json!({"maxRunning": 4}),
            json!({"maxRunning": 6, "sandboxIdleMinutes": null, "providerSignIns": false}),
        ]
    );
    assert_eq!(rig.typed(), "6");

    // Typing alone saves nothing; Save does, and not what can't be.
    page.update(rig.cx, |page, cx| page.fixture_type_maximum("0", cx));
    assert!(!rig.shows("cloud-use-most-save"));
    page.update(rig.cx, |page, cx| page.apply_maximum(cx));
    page.update(rig.cx, |page, cx| page.fixture_type_maximum("12", cx));
    assert_eq!(sent.lock().unwrap().len(), 2);
    rig.click("cloud-use-most-save");
    rpc.settle(rig.cx, &runtime, |cx| idle(&page, cx));
    assert_eq!(
        sent.lock().unwrap().last().unwrap(),
        &json!({"maxRunning": 12})
    );
    assert!(!rig.shows("cloud-use-most-save"));

    // The edge says no: what was, and why.
    page.update(rig.cx, |page, cx| {
        page.save_use(CloudUseField::WarnAt, Some(2), cx)
    });
    rpc.settle(rig.cx, &runtime, |cx| idle(&page, cx));
    page.read_with(rig.cx, |page, cx| {
        assert_eq!(page.shown_use(cx).unwrap().warn_at, Some(8));
        assert!(
            page.error
                .as_ref()
                .unwrap()
                .starts_with("Couldn’t change how agents use Cloud")
        );
    });

    // Turned off, the number stays in the field for next time.
    page.update(rig.cx, |page, cx| {
        page.save_use(CloudUseField::MaxRunning, None, cx)
    });
    rpc.settle(rig.cx, &runtime, |cx| idle(&page, cx));
    assert_eq!(rig.typed(), "12");
    assert_eq!(
        rig.state.read_with(rig.cx, |state, _| state
            .cloud_use
            .clone()
            .unwrap()
            .max_running),
        None
    );
}
