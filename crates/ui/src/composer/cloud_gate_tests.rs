use super::*;
use halterio_proto::{
    CLOUD_PROVIDER_NEEDED, CloudComputers, CloudProviderState, CloudProviders, CloudState,
    CloudStatus,
};

fn providers(connections: serde_json::Value) -> CloudProviders {
    serde_json::from_value(serde_json::json!({
        "providers": [{
            "id": "boat", "name": "Boat", "uses": ["computers", "sandboxes"],
            "connect": ["key"], "about": "", "billingUrl": "https://boat.example/billing",
        }],
        "connections": connections,
        "available": true,
    }))
    .unwrap()
}

/// Signed in, on a project from GitHub, with nothing connected.
fn unconnected() -> AppState {
    let mut state = AppState::new();
    state.local_device_id = Some("mac".into());
    state.devices = serde_json::from_value(serde_json::json!([
        {"id": "mac", "name": "Studio", "platform": "macos", "lastSeenAt": null},
    ]))
    .unwrap();
    state.spaces = serde_json::from_value(serde_json::json!([{
        "id": "app", "deviceId": "mac", "path": "/code/app", "gitDetected": true,
        "githubRepo": "Acme/App", "createdAt": "2026-11-11T00:00:00Z",
    }]))
    .unwrap();
    state.selected_space = Some("app".into());
    state.auth = Some(halterio_proto::AuthState::SignedIn {
        user: halterio_proto::UserProfile {
            id: "u".into(),
            email: "u@example.com".into(),
            name: None,
        },
        org_id: Some("org".into()),
    });
    state.cloud_status = Some(CloudStatus {
        provider: Some(CloudProviderState::None),
        ..Default::default()
    });
    state.cloud_providers = Some(providers(serde_json::json!([])));
    state.set_cloud_computers(&CloudComputers::default());
    state
}

/// Nothing connected: the device menu still offers Cloud, and a send there
/// keeps the message and says what's missing. Connecting answers it; the
/// first computer is then agreed to once.
#[gpui::test]
fn a_send_with_nothing_connected_stays_in_the_composer(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| cx.set_global(Theme::dark()));
    let state = cx.new(|_| unconnected());
    let composer = cx.new(|cx| Composer::new(state.clone(), cx));
    composer.update(cx, |composer, cx| {
        composer
            .pickers
            .update(cx, |pickers, cx| pickers.fixture_pick_cloud(cx));
        assert!(composer.pickers.read(cx).runs_on_cloud(cx));
        composer
            .input
            .update(cx, |input, cx| input.set_text("Fix the build", cx));
        assert_eq!(composer.held_gate(cx), None, "nothing said before a send");
        assert!(!composer.send_blocked(cx), "the button still answers");
        composer.submit(false, cx);
        assert_eq!(composer.held_gate(cx), Some(CloudGate::Connect));
        assert_eq!(composer.input.read(cx).text(), "Fix the build");
        assert!(composer.failure.is_none());
    });
    // Connected: that notice is answered, and the next send names what it
    // makes. No engine here, so a send that goes shows its own error.
    state.update(cx, |state, _| {
        state.cloud_providers = Some(providers(serde_json::json!([
            {"id": "cx-1", "provider": "boat", "status": "connected"},
        ])));
        state.cloud_status = Some(CloudStatus {
            state: CloudState::Ready,
            device_id: Some("cloud-1".into()),
            available: true,
            provider: Some(CloudProviderState::Connected),
            ..Default::default()
        });
        state.cloud_repos = Some(vec![halterio_proto::GithubRepo {
            full_name: "acme/app".into(),
            clone_url: "https://github.com/acme/app.git".into(),
            default_branch: "main".into(),
            private: true,
            description: None,
            pushed_at: 0,
        }]);
    });
    composer.update(cx, |composer, cx| {
        composer.cloud_hold = CloudHold::default();
        composer.submit(false, cx);
        assert!(matches!(
            composer.held_gate(cx),
            Some(CloudGate::FirstComputer { .. })
        ));
        assert!(composer.failure.is_none());
        let gate = composer.held_gate(cx).unwrap();
        composer.settle_cloud_gate(&gate, cx);
        assert_eq!(composer.held_gate(cx), None);
        assert_eq!(
            composer
                .state
                .read(cx)
                .first_computer_agreement()
                .and_then(|agreed| agreed.provider)
                .as_deref(),
            Some("boat")
        );
        assert_eq!(
            composer.failure.as_deref(),
            Some(crate::user_error::STARTING)
        );
    });
}

/// The window thought there was a computer and the engine found none: the
/// refusal becomes the question, over the draft it gave back. The yes goes
/// with the next send, and only that one.
#[gpui::test]
fn a_send_refused_for_no_computer_becomes_the_question(cx: &mut gpui::TestAppContext) {
    use halterio_proto::cloud_chats::{FIRST_COMPUTER_NEEDED, FIRST_COMPUTER_PARAM};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (out, mut requests) = tokio::sync::mpsc::channel::<String>(256);
    let (replies, inbound) = tokio::sync::mpsc::channel::<String>(64);
    let engine = {
        let _guard = runtime.enter();
        crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound))
    };
    let answer = |reply: serde_json::Value| {
        runtime.block_on(async {
            replies.send(reply.to_string()).await.unwrap();
            while replies.capacity() < replies.max_capacity() {
                tokio::task::yield_now().await;
            }
        })
    };
    // The next op of this name, everything else but what matters unanswered.
    let mut sent = |op: &str, cx: &mut gpui::TestAppContext| {
        cx.run_until_parked();
        let mut found = None;
        while let Ok(frame) = requests.try_recv() {
            let frame: serde_json::Value = serde_json::from_str(&frame).unwrap();
            if frame["params"]["op"] == op {
                found = Some(frame);
            }
        }
        found
    };
    cx.update(|cx| cx.set_global(Theme::dark()));
    let state = cx.new(|_| {
        let mut state = unconnected();
        state.set_test_engine(engine);
        state.cloud_status = Some(CloudStatus {
            state: CloudState::Ready,
            device_id: Some("cloud-1".into()),
            available: true,
            provider: Some(CloudProviderState::Connected),
            ..Default::default()
        });
        state.cloud_providers = Some(providers(serde_json::json!([
            {"id": "cx-1", "provider": "boat", "status": "connected"},
        ])));
        state.cloud_repos = Some(vec![halterio_proto::GithubRepo {
            full_name: "acme/app".into(),
            clone_url: "https://github.com/acme/app.git".into(),
            default_branch: "main".into(),
            private: true,
            description: None,
            pushed_at: 0,
        }]);
        state.set_cloud_computers(&CloudComputers {
            computers: vec![halterio_proto::CloudComputer {
                id: "cc-gone".into(),
                name: "Cloud computer".into(),
                state: "stopped".into(),
                ..Default::default()
            }],
            available: true,
            ..Default::default()
        });
        state
    });
    let composer = cx.new(|cx| Composer::new(state, cx));
    composer.update(cx, |composer, cx| {
        composer
            .pickers
            .update(cx, |pickers, cx| pickers.fixture_pick_cloud(cx));
        assert_eq!(composer.cloud_gate(cx), None);
        composer
            .input
            .update(cx, |input, cx| input.set_text("Fix the build", cx));
        composer.submit(false, cx);
    });
    let create = sent("createChat", cx).expect("the send");
    assert_eq!(create["params"]["cloud"], true);
    assert_eq!(
        create["params"][FIRST_COMPUTER_PARAM],
        serde_json::Value::Null
    );
    answer(serde_json::json!({"id": create["id"], "err": FIRST_COMPUTER_NEEDED}));
    let delete = sent("deleteChat", cx).expect("no empty chat is left");
    answer(serde_json::json!({"id": delete["id"], "ok": {}}));
    cx.run_until_parked();
    composer.update(cx, |composer, cx| {
        assert_eq!(composer.failure, None, "a question, not a failure");
        assert_eq!(composer.input.read(cx).text(), "Fix the build");
        let gate = composer.held_gate(cx).expect("asked");
        assert!(matches!(gate, CloudGate::FirstComputer { .. }));
        composer.settle_cloud_gate(&gate, cx);
    });
    let create = sent("createChat", cx).expect("sent again");
    assert_eq!(create["params"][FIRST_COMPUTER_PARAM]["provider"], "boat");
    answer(serde_json::json!({"id": create["id"], "err": "Couldn’t reach Cloud."}));
    if let Some(delete) = sent("deleteChat", cx) {
        answer(serde_json::json!({"id": delete["id"], "ok": {}}));
    }
    cx.run_until_parked();
    composer.read_with(cx, |composer, cx| {
        assert!(composer.failure.is_some());
        assert_eq!(composer.state.read(cx).first_computer_agreement(), None);
    });
}

/// A chat on a machine its provider won't start is held; the same chat while
/// the machine runs, and a chat elsewhere, aren't.
#[gpui::test]
fn a_chat_asleep_at_a_lost_provider_is_held(cx: &mut gpui::TestAppContext) {
    let state = cx.new(|_| {
        let mut state = unconnected();
        state.cloud_status = Some(CloudStatus {
            state: CloudState::Ready,
            device_id: Some("cloud-1".into()),
            available: true,
            provider: Some(CloudProviderState::NeedsReconnect),
            ..Default::default()
        });
        state.chats = serde_json::from_value(serde_json::json!([
            {"id": "on-cloud", "title": "A", "deviceId": "dev-cc", "createdAt": "2026-11-11T00:00:00Z", "archived": false},
            {"id": "on-laptop", "title": "B", "deviceId": "mac", "createdAt": "2026-11-11T00:00:00Z", "archived": false},
        ]))
        .unwrap();
        state.set_cloud_computers(&CloudComputers {
            computers: vec![halterio_proto::CloudComputer {
                id: "cc-1".into(),
                name: "Cloud computer".into(),
                state: "stopped".into(),
                device_id: Some("dev-cc".into()),
                provider: Some("boat".into()),
                connection_id: Some("cx-1".into()),
                ..Default::default()
            }],
            available: true,
            ..Default::default()
        });
        state
    });
    let composer = cx.new(|cx| Composer::new(state.clone(), cx));
    let gate = |chat: &str, cx: &mut gpui::TestAppContext| {
        state.update(cx, |state, _| state.selected_chat = Some(chat.into()));
        composer.read_with(cx, |composer, cx| composer.cloud_gate(cx))
    };
    assert_eq!(
        gate("on-cloud", cx),
        Some(CloudGate::Reconnect {
            name: Some("Boat".into())
        })
    );
    assert_eq!(gate("on-laptop", cx), None);
    state.update(cx, |state, _| {
        state.devices.push(
            serde_json::from_value(serde_json::json!({
                "id": "dev-cc", "name": "Cloud computer", "platform": "linux",
                "lastSeenAt": chrono::Utc::now(),
            }))
            .unwrap(),
        );
    });
    assert_eq!(gate("on-cloud", cx), None);
}

/// The edge offers no provider (production until it does): the device menu
/// shows no Cloud. A send to a project that lives on Cloud stays in the
/// composer and says so, with nothing to press.
#[gpui::test]
fn no_provider_to_connect_offers_no_cloud(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| cx.set_global(Theme::dark()));
    let state = cx.new(|_| unconnected());
    let composer = cx.new(|cx| Composer::new(state.clone(), cx));
    composer.update(cx, |composer, cx| {
        composer
            .pickers
            .update(cx, |pickers, cx| pickers.fixture_pick_cloud(cx));
        assert!(composer.pickers.read(cx).runs_on_cloud(cx));
    });
    // The list says there is none after all.
    state.update(cx, |state, _| {
        state.cloud_providers = Some(CloudProviders::default().from_edge());
    });
    composer.update(cx, |composer, cx| {
        assert!(!composer.pickers.read(cx).runs_on_cloud(cx));
        assert_eq!(composer.cloud_gate(cx), None);
    });
    state.update(cx, |state, cx| {
        let mut on_cloud = state.spaces[0].clone();
        on_cloud.id = "cloud-app".into();
        on_cloud.device_id = "cloud-account".into();
        state.spaces = vec![on_cloud];
        state.selected_space = Some("cloud-app".into());
        cx.notify();
    });
    composer.update(cx, |composer, cx| {
        composer
            .input
            .update(cx, |input, cx| input.set_text("Fix the build", cx));
        // The menu's one row says it too, and can't be picked.
        composer
            .pickers
            .update(cx, |pickers, cx| pickers.fixture_pick_cloud(cx));
        composer.submit(false, cx);
        let gate = composer.held_gate(cx).unwrap();
        assert_eq!(gate, CloudGate::Unavailable);
        assert_eq!(gate.action(), None);
        assert_eq!(composer.input.read(cx).text(), "Fix the build");
    });
    // The engine's own words for it lead nowhere either.
    assert_eq!(provider_fix(halterio_proto::CLOUD_NOT_OFFERED, None), None);
}

#[test]
fn a_refused_send_leads_to_what_helps() {
    let billing = Some((
        "Boat".to_string(),
        "https://boat.example/billing".to_string(),
    ));
    assert_eq!(
        provider_fix(CLOUD_PROVIDER_NEEDED, billing.clone()),
        Some(ProviderFix::Settings("Connect a cloud provider"))
    );
    let refused = "Couldn’t send: Your cloud provider said no: Boat: your trial ended.";
    assert_eq!(
        provider_fix(refused, billing.clone()),
        Some(ProviderFix::Billing {
            label: "Boat’s billing page".into(),
            url: "https://boat.example/billing".into(),
        })
    );
    assert_eq!(
        provider_fix(refused, None),
        Some(ProviderFix::Settings("Open Settings"))
    );
    assert_eq!(provider_fix("Couldn’t send: no network.", billing), None);
}
