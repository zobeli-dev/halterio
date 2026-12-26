use super::*;
use halterio_proto::{CloudComputers, CloudProviderState, CloudStatus};

fn info(id: &str, name: &str, uses: &[&str], connect: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "id": id, "name": name, "uses": uses, "connect": connect,
        "about": "Linux machines that sleep when idle.",
        "costNote": format!("From $20 a month at {name}."),
        "keyUrl": format!("https://{id}.example/keys"),
        "keyHint": "Allow: create, read.",
        "billingUrl": format!("https://{id}.example/billing"),
    })
}

fn list(connections: serde_json::Value) -> CloudProviders {
    serde_json::from_value(serde_json::json!({
        "providers": [
            info("boat", "Boat", &["computers", "sandboxes"], &["browser", "key"]),
            info("sprites", "Fly.io Sprites", &["computers", "sandboxes"], &["key"]),
            info("railway", "Railway", &["sandboxes"], &["browser"]),
        ],
        "connections": connections,
        "available": true,
    }))
    .unwrap()
}

fn connection(id: &str, provider: &str, computers: u32, sandboxes: u32) -> serde_json::Value {
    serde_json::json!({
        "id": id, "provider": provider, "account": "ada@example.com", "kind": "key",
        "status": "connected", "computers": computers, "sandboxes": sandboxes,
        "machines": [
            {"id": "default", "vcpu": 4, "memoryGb": 8, "rate": 1, "price": "$0.036 an hour"},
            {"id": "large", "vcpu": 8, "memoryGb": 16, "rate": 1},
        ],
    })
}

struct Rig<'a> {
    page: Entity<CloudPage>,
    state: Entity<crate::state::AppState>,
    cx: &'a mut gpui::VisualTestContext,
}

impl Rig<'_> {
    fn show(&mut self, list: CloudProviders) {
        self.state.update(self.cx, |state, cx| {
            state.set_cloud_providers(list, cx);
        });
        self.draw();
    }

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
        self.draw();
    }
}

fn rig(cx: &mut gpui::TestAppContext) -> (tempfile::TempDir, Rig<'_>) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
        halterio_editor::init(cx);
        cx.set_global(Theme::default());
    });
    let state = cx.new(|_| {
        let mut state = crate::state::AppState::new();
        state.cloud_status = Some(CloudStatus {
            provider: Some(CloudProviderState::None),
            ..Default::default()
        });
        state
    });
    let (page, cx) = cx.add_window_view(|_, cx| CloudPage::new(state.clone(), cx));
    cx.simulate_resize(gpui::size(px(900.0), px(1600.0)));
    (dir, Rig { page, state, cx })
}

/// A row per provider until one is connected; an edge from before providers
/// (not available) has no section, and no pairing row either.
#[gpui::test]
fn every_provider_can_be_connected_and_an_older_edge_shows_none(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    assert!(!rig.shows("cloud-own-server-pair"), "not read yet");
    rig.show(CloudProviders::default());
    assert!(!rig.shows("cloud-own-server-pair"), "an older edge");
    rig.show(list(serde_json::json!([])));
    for selector in [
        "cloud-provider-connect-boat",
        "cloud-provider-connect-sprites",
        "cloud-provider-connect-railway",
        "cloud-own-server-pair",
    ] {
        assert!(rig.shows(selector), "{selector}");
    }
    // A provider offers its own ways in.
    rig.click("cloud-provider-connect-boat");
    assert!(rig.shows("cloud-provider-sign-in") && rig.shows("cloud-provider-save-key"));
    rig.click("cloud-provider-connect-sprites");
    assert!(!rig.shows("cloud-provider-sign-in") && rig.shows("cloud-provider-save-key"));
    rig.click("cloud-provider-connect-railway");
    assert!(rig.shows("cloud-provider-sign-in") && !rig.shows("cloud-provider-save-key"));
    // Escape closes the form, then has nothing left to do here.
    rig.page.update(rig.cx, |page, cx| {
        assert!(page.dismiss_on_escape(cx));
        assert!(!page.dismiss_on_escape(cx));
    });
    assert!(!rig.shows("cloud-provider-sign-in"));
}

/// An empty key is asked for, not sent.
#[gpui::test]
fn an_empty_key_is_not_sent(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    rig.show(list(serde_json::json!([])));
    rig.click("cloud-provider-connect-sprites");
    rig.page.update(rig.cx, |page, cx| {
        page.save_key(cx);
        let connect = page.providers.connect.as_ref().unwrap();
        assert!(matches!(connect.step, Step::Choose));
        assert_eq!(connect.error.as_deref(), Some("Paste a key first."));
    });
}

/// With one connected the others fold away, and which account new ones go
/// to is asked only of those that can make them.
#[gpui::test]
fn defaults_are_a_question_only_with_a_choice(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    rig.show(list(serde_json::json!([connection("cx-1", "boat", 1, 2)])));
    assert!(!rig.shows("cloud-provider-connect-sprites"));
    assert!(!rig.shows("cloud-default-sandboxes"));
    // Railway runs sandboxes only.
    rig.show(list(serde_json::json!([
        connection("cx-1", "boat", 1, 2),
        connection("cx-2", "railway", 0, 0),
    ])));
    assert!(rig.shows("cloud-default-sandboxes"));
    assert!(!rig.shows("cloud-default-computers"));
    rig.show(list(serde_json::json!([
        connection("cx-1", "boat", 1, 2),
        connection("cx-3", "sprites", 0, 0),
    ])));
    assert!(rig.shows("cloud-default-computers"));
}

/// Disconnecting always takes a second click.
#[gpui::test]
fn disconnecting_asks_first(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    rig.show(list(serde_json::json!([connection("cx-1", "boat", 1, 2)])));
    assert!(!rig.shows("cloud-provider-disconnect-confirm"));
    rig.click("cloud-provider-disconnect-boat");
    assert!(rig.shows("cloud-provider-leave-machines"));
    rig.page.read_with(rig.cx, |page, _| {
        assert!(page.providers.busy.is_none(), "nothing sent yet");
    });
}

/// A machine the page doesn't count (one still being deleted) stops the
/// disconnect: the question then offers to leave it there.
#[gpui::test]
fn a_disconnect_refused_for_machines_offers_to_leave_them(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    rig.show(list(serde_json::json!([connection("cx-1", "boat", 0, 0)])));
    rig.click("cloud-provider-disconnect-boat");
    assert!(!rig.shows("cloud-provider-leave-machines"));
    rig.page.update(rig.cx, |page, cx| {
        let refused = |text: &str| halterio_rpc::RpcError::Failed(text.into());
        page.provider_call_failed("disconnect it", &refused("Cloud is having trouble."));
        assert!(page.error.take().is_some() && !page.providers.machines_left);
        page.provider_call_failed(
            "disconnect it",
            &refused("Halterio still has machines in your Boat account. Delete them first, or disconnect and keep them there."),
        );
        assert!(page.error.is_none(), "the question says it");
        cx.notify();
    });
    assert!(rig.shows("cloud-provider-leave-machines"));
    // Asked anew, it starts over.
    rig.page.update(rig.cx, |page, cx| {
        assert!(page.dismiss_on_escape(cx));
    });
    rig.click("cloud-provider-disconnect-boat");
    assert!(rig.shows("cloud-provider-disconnect-confirm"));
    assert!(!rig.shows("cloud-provider-leave-machines"));
}

/// The edge won't swap an account while machines are left in the one that is
/// connected, or being made there: the form says which, and stays. Leaving
/// them there can be refused for that too.
#[gpui::test]
fn what_the_edge_refuses_is_said_where_it_was_asked(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    let refused = |text: &str| halterio_rpc::RpcError::Failed(text.into());
    let left = "Halterio still has machines in your Boat account. Delete them first, or disconnect and keep them there: running ones keep running, and Boat bills you for them.";
    let busy = "A machine is being made in your Boat account. Try again in a minute.";
    rig.show(list(serde_json::json!([connection("cx-1", "boat", 1, 0)])));
    for text in [left, busy] {
        rig.page.update(rig.cx, |page, cx| {
            page.fixture_connect("boat", false, None, cx);
            let message = crate::user_error::rpc("connect it", &refused(text));
            page.connect_failed("boat", message, cx);
            let connect = page.providers.connect.as_ref().unwrap();
            assert!(matches!(connect.step, Step::Choose));
            assert_eq!(
                connect.error.as_deref(),
                Some(format!("Couldn’t connect it. {text}").as_str())
            );
            assert!(page.dismiss_on_escape(cx));
        });
    }
    rig.click("cloud-provider-disconnect-boat");
    rig.page.update(rig.cx, |page, _| {
        page.provider_call_failed("disconnect it", &refused(busy));
        assert!(!page.providers.machines_left);
        assert_eq!(
            page.error.as_deref(),
            Some(format!("Couldn’t disconnect it. {busy}").as_str())
        );
    });
}

/// The edge offers no provider and none is connected: no section, no word of
/// one, and what is there from before keeps its rows.
#[gpui::test]
fn no_provider_to_connect_leaves_what_is_there(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    let computers: CloudComputers = serde_json::from_value(serde_json::json!({
        "computers": [{
            "id": "cc-old", "name": "Cloud computer", "state": "stopped",
            "machine": "default", "createdAt": 1, "provider": "boat",
        }],
        "limit": 4, "available": true,
    }))
    .unwrap();
    rig.page.update(rig.cx, |page, cx| {
        page.fixture_computers(computers.clone(), Vec::new(), cx)
    });
    rig.show(CloudProviders::default().from_edge());
    assert!(!rig.shows("cloud-own-server-pair"));
    rig.page.read_with(rig.cx, |page, cx| {
        assert_eq!(page.billed_footnote(&computers, cx), None);
        assert_eq!(
            page.add_refusal(cx).as_deref(),
            Some("New Cloud computers aren’t available for this account yet.")
        );
    });
}

/// Whose account the computers are in is said only of the person's own:
/// one made on Halterio's account is billed to nobody.
#[gpui::test]
fn only_their_own_account_bills_them(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    rig.show(list(serde_json::json!([connection("cx-1", "boat", 1, 0)])));
    let computers = |computers: serde_json::Value| -> CloudComputers {
        serde_json::from_value(serde_json::json!({"computers": computers, "available": true}))
            .unwrap()
    };
    let mut own = serde_json::json!({
        "id": "cc-1", "name": "Cloud computer", "state": "ready", "machine": "default",
        "createdAt": 1, "provider": "boat",
    });
    let inherited = own.clone();
    own["connectionId"] = "cx-1".into();
    rig.page.read_with(rig.cx, |page, cx| {
        assert_eq!(
            page.billed_footnote(&computers(serde_json::json!([own])), cx)
                .as_deref(),
            Some("They run in your Boat account, and Boat bills you for them.")
        );
        for list in [
            serde_json::json!([inherited]),
            serde_json::json!([own, inherited]),
        ] {
            assert_eq!(page.billed_footnote(&computers(list), cx), None);
        }
    });
}

#[gpui::test]
fn your_own_server_asks_for_the_pairing_screen(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    rig.show(list(serde_json::json!([])));
    let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let page = rig.page.clone();
    rig.cx.update(|_, cx| {
        let asked = asked.clone();
        cx.subscribe(&page, move |_, event: &CloudPageEvent, _| {
            asked.borrow_mut().push(event.clone())
        })
        .detach();
    });
    rig.click("cloud-own-server-pair");
    assert_eq!(*asked.borrow(), vec![CloudPageEvent::PairServer]);
}

/// "Add" offers the sizes of the account new computers go to, and says what
/// to do where none can be made.
#[gpui::test]
fn a_new_computer_has_its_providers_sizes(cx: &mut gpui::TestAppContext) {
    let (_dir, mut rig) = rig(cx);
    // Boat's "small" is too small for a Cloud computer: the edge names it on
    // the connection, for sandboxes, and leaves it out here.
    let computers = serde_json::from_value(serde_json::json!({
        "computers": [], "limit": 4, "available": true,
        "machines": [
            {"id": "default", "vcpu": 4, "memoryGb": 8, "rate": 1},
            {"id": "large", "vcpu": 8, "memoryGb": 16, "rate": 1},
        ],
    }))
    .unwrap();
    rig.page.update(rig.cx, |page, cx| {
        page.fixture_computers(computers, Vec::new(), cx)
    });
    let mut boat = connection("cx-1", "boat", 0, 0);
    boat["machines"].as_array_mut().unwrap().insert(
        0,
        serde_json::json!({"id": "small", "vcpu": 2, "memoryGb": 4, "rate": 1}),
    );
    rig.show(list(serde_json::json!([boat])));
    rig.page.read_with(rig.cx, |page, cx| {
        let sizes = page.add_sizes(cx);
        assert_eq!(
            sizes
                .iter()
                .map(|size| size.id.as_str())
                .collect::<Vec<_>>(),
            ["default", "large"]
        );
        assert_eq!(sizes[0].label, "4 cores, 8 GB");
        assert_eq!(sizes[0].price.as_deref(), Some("$0.036 an hour"));
        assert_eq!(page.add_refusal(cx), None);
    });
    assert!(rig.shows("cloud-computer-size"));
    rig.show(list(serde_json::json!([connection(
        "cx-2", "railway", 0, 0
    )])));
    rig.page.read_with(rig.cx, |page, cx| {
        assert_eq!(
            page.add_refusal(cx).as_deref(),
            Some("Connect Boat or Fly.io Sprites above to add one.")
        );
    });
    assert!(!rig.shows("cloud-computer-size"));
    let mut lost = connection("cx-1", "boat", 0, 0);
    lost["status"] = "needsReconnect".into();
    rig.show(list(serde_json::json!([lost])));
    rig.page.read_with(rig.cx, |page, cx| {
        assert_eq!(
            page.add_refusal(cx).as_deref(),
            Some("Reconnect Boat above to add one.")
        );
    });
}
