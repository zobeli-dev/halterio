use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::*;
use crate::remote_access::{RemoteAccess, default_scopes};

const NOW: u64 = 1_800_000_000;

/// A test engine: requests the UI sends, and a channel to answer them.
struct Wire {
    runtime: tokio::runtime::Runtime,
    requests: mpsc::Receiver<String>,
    replies: mpsc::Sender<String>,
}

impl Wire {
    fn new() -> (Wire, crate::state::EngineHandle) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (out, requests) = mpsc::channel(16);
        let (replies, inbound) = mpsc::channel(16);
        let engine = {
            let _guard = runtime.enter();
            crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound))
        };
        (
            Wire {
                runtime,
                requests,
                replies,
            },
            engine,
        )
    }

    /// The next request the UI sent, if any.
    fn next(&mut self, cx: &mut gpui::TestAppContext) -> Option<Value> {
        cx.run_until_parked();
        let text = self.requests.try_recv().ok()?;
        Some(serde_json::from_str(&text).unwrap())
    }

    fn reply(&self, request: &Value, ok: Value, cx: &mut gpui::TestAppContext) {
        let reply = json!({ "id": request["id"], "ok": ok }).to_string();
        let replies = self.replies.clone();
        self.runtime.block_on(async move {
            replies.send(reply).await.unwrap();
            tokio::task::yield_now().await;
        });
        cx.run_until_parked();
    }
}

fn init(cx: &mut gpui::TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        crate::settings::init(Default::default(), dir.path(), cx);
        halterio_editor::init(cx);
        cx.set_global(crate::theme::Theme::default());
    });
    dir
}

fn status() -> Status {
    Status {
        enabled: true,
        bind: "lan".into(),
        port: 28655,
        listening: true,
        addresses: vec!["192.168.1.20:28655".into()],
        fingerprint: Some("7f3a-91c2-0b6e-d415".into()),
        tailnet: false,
        error: None,
        allow_older_apps: Some(true),
    }
}

fn device(id: &str, connections: usize) -> PairedDevice {
    PairedDevice {
        id: id.into(),
        name: format!("Device {id}"),
        platform: "ios".into(),
        scopes: default_scopes("ios"),
        created_at: NOW - 100,
        last_seen_at: Some(NOW - 10),
        revoked: false,
        fingerprint: "aaaa-bbbb-cccc-dddd".into(),
        connections,
        origin: "paired".into(),
        kind: None,
    }
}

fn pending(id: &str, platform: &str, scopes: Scopes) -> PendingPairing {
    PendingPairing {
        request_id: id.into(),
        via: "qr".into(),
        name: "New phone".into(),
        platform: platform.into(),
        app_version: "1.0".into(),
        client_fingerprint: "e41b-07c9-5d2a-b36f".into(),
        suggested_scopes: scopes,
        confirm_fingerprint: false,
        expires_at: NOW + 60,
    }
}

fn offer(expires_at: u64) -> OfferTicket {
    OfferTicket {
        uri: "halterio://pair?v=1".into(),
        code: "7KQM-3XWD-9HTV".into(),
        expires_at,
    }
}

/// The page over fixed data; `engine` answers its calls when given.
fn page(
    cx: &mut gpui::TestAppContext,
    engine: Option<crate::state::EngineHandle>,
    offer: Option<OfferTicket>,
    devices: Vec<PairedDevice>,
) -> gpui::WindowHandle<RemoteAccessPage> {
    cx.add_window(|_, cx| {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            if let Some(engine) = engine {
                state.set_test_engine(engine);
            }
            state
        });
        let model = cx.new(|cx| RemoteAccess::fixture(state.clone(), status(), Vec::new(), cx));
        RemoteAccessPage::fixture(
            state,
            model,
            offer,
            PairingView::default(),
            devices,
            Vec::new(),
            NOW,
            cx,
        )
    })
}

#[gpui::test]
fn the_offer_counts_down_and_disappears_when_it_expires(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let window = page(cx, None, Some(offer(NOW + 300)), Vec::new());
    window
        .update(cx, |page, _, cx| {
            let left = |page: &RemoteAccessPage| {
                page.offer
                    .as_ref()
                    .and_then(|o| crate::remote_access::countdown(o.expires_at, page.now()))
            };
            assert_eq!(left(page).as_deref(), Some("5:00"));
            page.set_clock(NOW + 241, cx);
            assert_eq!(left(page).as_deref(), Some("0:59"));
            page.set_clock(NOW + 300, cx);
            assert!(page.offer.is_none(), "an expired offer is gone");

            // A request waiting for approval times out the same way.
            page.apply_pairing(
                PairingView {
                    pending: Some(pending("pr_1", "ios", default_scopes("ios"))),
                    host_fingerprint: String::new(),
                },
                cx,
            );
            page.set_clock(NOW + 59, cx);
            assert!(page.pairing.pending.is_some());
            page.set_clock(NOW + 60, cx);
            assert!(page.pairing.pending.is_none());
        })
        .unwrap();
}

#[gpui::test]
fn the_approval_sheet_starts_from_the_defaults_without_powerful_scopes(
    cx: &mut gpui::TestAppContext,
) {
    let _dir = init(cx);
    let window = page(cx, None, Some(offer(NOW + 300)), Vec::new());
    window
        .update(cx, |page, _, cx| {
            let view = |p: PendingPairing| PairingView {
                pending: Some(p),
                host_fingerprint: "7f3a-91c2-0b6e-d415".into(),
            };
            page.apply_pairing(view(pending("pr_1", "ios", default_scopes("ios"))), cx);
            assert_eq!(page.approval_scopes, Scopes::phone());

            page.apply_pairing(view(pending("pr_2", "macos", default_scopes("macos"))), cx);
            assert_eq!(page.approval_scopes, Scopes::computer());

            // A device asking for a shell doesn't get one ticked for it.
            let asks = Scopes::phone()
                .with(Scope::Terminal)
                .with(Scope::Admin)
                .with(Scope::Cloud);
            page.apply_pairing(view(pending("pr_3", "ios", asks)), cx);
            assert_eq!(page.approval_scopes, Scopes::phone());

            // The person's edits survive a repeat frame for the same request
            // and reset for a new one.
            page.toggle_approval_scope(Scope::Workspace, cx);
            page.apply_pairing(view(pending("pr_3", "ios", asks)), cx);
            assert!(page.approval_scopes.contains(Scope::Workspace));
            page.apply_pairing(view(pending("pr_4", "ios", default_scopes("ios"))), cx);
            assert!(!page.approval_scopes.contains(Scope::Workspace));
        })
        .unwrap();
}

#[gpui::test]
fn approving_sends_the_ticked_scopes_and_closes_the_sheet(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let (mut wire, engine) = Wire::new();
    let _guard = wire.runtime.enter();
    let window = page(cx, Some(engine), Some(offer(NOW + 300)), Vec::new());
    window
        .update(cx, |page, _, cx| {
            page.apply_pairing(
                PairingView {
                    pending: Some(pending("pr_1", "ios", default_scopes("ios"))),
                    host_fingerprint: String::new(),
                },
                cx,
            );
            page.toggle_approval_scope(Scope::Terminal, cx);
            page.toggle_approval_scope(Scope::Drive, cx);
            page.approve(cx);
        })
        .unwrap();
    let request = wire.next(cx).expect("ApprovePairing");
    assert_eq!(request["method"], "ApprovePairing");
    assert_eq!(request["params"]["requestId"], "pr_1");
    assert_eq!(request["params"]["fingerprintConfirmed"], false);
    assert_eq!(
        request["params"]["scopes"],
        json!(["observe", "review", "terminal"])
    );
    wire.reply(&request, json!({ "device": {} }), cx);
    window
        .update(cx, |page, _, _| {
            assert!(page.pairing.pending.is_none());
            assert!(page.offer.is_none(), "the offer is used up");
        })
        .unwrap();
    let reload = wire.next(cx).expect("the device list reloads");
    assert_eq!(reload["method"], "ListPairedDevices");
}

/// Security review R-12: a device that typed the code is approved only once
/// the person ticked that both screens show the same key.
#[gpui::test]
fn a_typed_code_waits_for_the_key_check(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let (mut wire, engine) = Wire::new();
    let _guard = wire.runtime.enter();
    let window = page(cx, Some(engine), Some(offer(NOW + 300)), Vec::new());
    window
        .update(cx, |page, _, cx| {
            let mut typed = pending("pr_2", "macos", default_scopes("macos"));
            typed.via = "code".into();
            typed.confirm_fingerprint = true;
            page.apply_pairing(
                PairingView {
                    pending: Some(typed),
                    host_fingerprint: "7f3a-91c2-0b6e-d415".into(),
                },
                cx,
            );
            assert!(!page.can_approve());
            page.approve(cx);
        })
        .unwrap();
    assert!(wire.next(cx).is_none(), "Approve does nothing yet");
    window
        .update(cx, |page, _, cx| {
            page.toggle_fingerprint_checked(cx);
            assert!(page.can_approve());
            page.approve(cx);
        })
        .unwrap();
    let request = wire.next(cx).expect("ApprovePairing");
    assert_eq!(request["method"], "ApprovePairing");
    assert_eq!(request["params"]["fingerprintConfirmed"], true);

    // A new request starts unticked.
    window
        .update(cx, |page, _, cx| {
            let mut typed = pending("pr_3", "macos", default_scopes("macos"));
            typed.confirm_fingerprint = true;
            page.apply_pairing(
                PairingView {
                    pending: Some(typed),
                    host_fingerprint: String::new(),
                },
                cx,
            );
            assert!(!page.fingerprint_checked);
            assert!(!page.can_approve());
        })
        .unwrap();
}

#[gpui::test]
fn rejecting_tells_the_engine_and_drops_the_offer(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let (mut wire, engine) = Wire::new();
    let _guard = wire.runtime.enter();
    let window = page(cx, Some(engine), Some(offer(NOW + 300)), Vec::new());
    window
        .update(cx, |page, _, cx| {
            page.apply_pairing(
                PairingView {
                    pending: Some(pending("pr_9", "ios", default_scopes("ios"))),
                    host_fingerprint: String::new(),
                },
                cx,
            );
            page.reject(cx);
            assert!(page.pairing.pending.is_none());
            assert!(page.offer.is_none());
        })
        .unwrap();
    let request = wire.next(cx).expect("RejectPairing");
    assert_eq!(request["method"], "RejectPairing");
    assert_eq!(request["params"]["requestId"], "pr_9");
}

#[gpui::test]
fn revoking_needs_a_confirmation(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let (mut wire, engine) = Wire::new();
    let _guard = wire.runtime.enter();
    let window = page(cx, Some(engine), None, vec![device("a", 1), device("b", 0)]);
    window
        .update(cx, |page, _, cx| {
            page.request_revoke("a".into(), cx);
            assert_eq!(page.confirm_revoke.as_deref(), Some("a"));
            // Escape backs out of the dialog, not out of Settings.
            assert!(page.dismiss_on_escape(cx));
            assert!(page.confirm_revoke.is_none());
            assert!(!page.dismiss_on_escape(cx));
            assert_eq!(page.active_devices().len(), 2, "nothing revoked yet");
        })
        .unwrap();
    assert!(wire.next(cx).is_none(), "cancelling sends nothing");

    window
        .update(cx, |page, _, cx| {
            page.request_revoke("a".into(), cx);
            page.confirm_revoke(cx);
            assert!(page.confirm_revoke.is_none());
            let left: Vec<_> = page.active_devices().iter().map(|d| d.id.clone()).collect();
            assert_eq!(left, ["b"]);
        })
        .unwrap();
    let request = wire.next(cx).expect("RevokePairedDevice");
    assert_eq!(request["method"], "RevokePairedDevice");
    assert_eq!(request["params"]["deviceId"], "a");
}

#[gpui::test]
fn editing_a_devices_scopes_saves_them(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let (mut wire, engine) = Wire::new();
    let _guard = wire.runtime.enter();
    let window = page(cx, Some(engine), None, vec![device("a", 0)]);
    window
        .update(cx, |page, _, cx| {
            page.toggle_device_scope("a", Scope::Drive, cx)
        })
        .unwrap();
    let request = wire.next(cx).expect("UpdatePairedDevice");
    assert_eq!(request["method"], "UpdatePairedDevice");
    assert_eq!(request["params"]["deviceId"], "a");
    assert_eq!(request["params"]["scopes"], json!(["observe", "review"]));
}

#[gpui::test]
fn the_activity_filter_keeps_one_devices_rows(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let window = page(cx, None, None, vec![device("a", 0), device("b", 0)]);
    window
        .update(cx, |page, _, cx| {
            let entry = |device: &str, at: u64| {
                AuditEntry::call(at, device, "WatchChats", None, Outcome::Ok)
            };
            let blocked = AuditEntry::event(4, "", halterio_remote::audit::Event::Blocked);
            page.audit = vec![blocked, entry("a", 3), entry("b", 2), entry("a", 1)];
            assert_eq!(page.visible_audit().count(), 4);
            // An event from someone who isn't paired has no device name.
            assert_eq!(page.device_name(""), "\u{2014}");
            page.set_audit_filter(Some("a".into()), cx);
            assert!(page.visible_audit().all(|e| e.device_id == "a"));
            assert_eq!(page.visible_audit().count(), 2);
        })
        .unwrap();
}

#[gpui::test]
fn the_pill_shows_paired_devices_only(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let (mut wire, engine) = Wire::new();
    let _guard = wire.runtime.enter();
    // An engine from before Direct Link isn't asked at all.
    let (mut old_wire, old) = Wire::new();
    cx.update(|cx| {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.set_test_engine(old);
            state
        });
        let model = cx.new(|cx| RemoteAccess::new(state, cx));
        assert!(model.read(cx).status().is_none());
    });
    assert!(old_wire.next(cx).is_none());

    let engine = engine.with_test_capability(halterio_proto::capabilities::REMOTE_LINK_V1);
    let model = cx.update(|cx| {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.set_test_engine(engine);
            state
        });
        cx.new(|cx| RemoteAccess::new(state, cx))
    });
    let request = wire.next(cx).expect("RemoteStatus");
    assert_eq!(request["method"], "RemoteStatus");
    // Off, and never had a key: nothing is paired, and nothing may ask the
    // engine to open its host (that would mint a key).
    wire.reply(
        &request,
        json!({ "enabled": false, "bind": "lan", "port": 28655, "listening": false,
                "addresses": [], "fingerprint": null }),
        cx,
    );
    assert!(wire.next(cx).is_none(), "no presence watch without a key");
    cx.update(|cx| assert!(model.read(cx).presence().is_empty()));

    // Turned on: the presence watch starts.
    cx.update(|cx| model.update(cx, |model, cx| model.set_status(status(), cx)));
    let watch = wire.next(cx).expect("WatchRemotePresence");
    assert_eq!(watch["method"], "WatchRemotePresence");
    cx.update(|cx| assert!(model.read(cx).presence().is_empty(), "on, nothing paired"));

    let presence = |name: &str, connections: usize| Presence {
        device_id: name.into(),
        name: name.into(),
        platform: "ios".into(),
        connections,
        last_seen_at: Some(NOW),
    };
    cx.update(|cx| {
        model.update(cx, |model, cx| {
            model.set_presence(vec![presence("iPhone", 0), presence("iPad", 0)], cx)
        });
        assert_eq!(model.read(cx).presence().len(), 2);
        model.update(cx, |model, cx| {
            model.set_presence(vec![presence("iPad", 1), presence("iPhone", 0)], cx)
        });
        let first = &model.read(cx).presence()[0];
        assert_eq!(first.name, "iPad");
        assert_eq!(first.connections, 1);
        model.update(cx, |model, cx| model.set_presence(Vec::new(), cx));
        assert!(model.read(cx).presence().is_empty());
    });
}

impl Wire {
    /// One item on the stream `request` opened.
    fn item(&self, request: &Value, item: Value, cx: &mut gpui::TestAppContext) {
        let frame = json!({ "id": request["id"], "item": item }).to_string();
        let replies = self.replies.clone();
        self.runtime.block_on(async move {
            replies.send(frame).await.unwrap();
            tokio::task::yield_now().await;
        });
        cx.run_until_parked();
    }
}

fn type_into(
    window: &gpui::WindowHandle<RemoteAccessPage>,
    offer: &str,
    address: &str,
    cx: &mut gpui::TestAppContext,
) {
    let (offer, address) = (offer.to_string(), address.to_string());
    window
        .update(cx, |page, _, cx| {
            page.hosts
                .offer_input
                .update(cx, |input, cx| input.set_text(offer, cx));
            page.hosts
                .address_input
                .update(cx, |input, cx| input.set_text(address, cx));
        })
        .unwrap();
}

#[gpui::test]
fn connecting_with_a_link_waits_then_pairs(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let (mut wire, engine) = Wire::new();
    let _guard = wire.runtime.enter();
    let window = page(cx, Some(engine), None, Vec::new());
    type_into(&window, "  halterio://pair?v=1&d=studio ", "", cx);
    window
        .update(cx, |page, _, cx| page.connect_host(cx))
        .unwrap();
    let request = wire.next(cx).expect("AddRemoteHost");
    assert_eq!(request["method"], "AddRemoteHost");
    assert_eq!(request["params"]["link"], "halterio://pair?v=1&d=studio");
    assert!(request["params"]["address"].is_null());

    wire.item(
        &request,
        json!({ "event": "waiting", "fingerprint": "5be0-21d9-7c4a-e803", "address": "10.0.0.2:28655" }),
        cx,
    );
    window
        .update(cx, |page, _, _| {
            assert_eq!(
                page.hosts.attempt,
                Some(Attempt::Waiting {
                    fingerprint: "5be0-21d9-7c4a-e803".into(),
                    address: "10.0.0.2:28655".into(),
                })
            );
        })
        .unwrap();
    wire.item(
        &request,
        json!({ "event": "paired", "host": { "name": "Studio" } }),
        cx,
    );
    window
        .update(cx, |page, _, cx| {
            assert!(page.hosts.attempt.is_none());
            assert!(!page.hosts.form_open);
            assert!(page.hosts.offer_input.read(cx).text().is_empty());
            assert!(page.error.is_none());
        })
        .unwrap();
}

#[gpui::test]
fn a_code_needs_an_address_and_a_refusal_is_shown(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let (mut wire, engine) = Wire::new();
    let _guard = wire.runtime.enter();
    let window = page(cx, Some(engine), None, Vec::new());
    type_into(&window, "7KQM-3XWD-9HTV", "", cx);
    window
        .update(cx, |page, _, cx| {
            page.connect_host(cx);
            assert!(page.hosts.attempt.is_none());
            assert!(page.error.take().is_some(), "asks for the address");
        })
        .unwrap();
    assert!(wire.next(cx).is_none());

    type_into(&window, "7KQM-3XWD-9HTV", "10.0.0.2", cx);
    window
        .update(cx, |page, _, cx| page.connect_host(cx))
        .unwrap();
    let request = wire.next(cx).expect("AddRemoteHost");
    assert_eq!(request["params"]["code"], "7KQM-3XWD-9HTV");
    assert_eq!(request["params"]["address"], "10.0.0.2");
    // Rendering moves the error into a toast, so read it straight off the
    // handler.
    window
        .update(cx, |page, _, cx| {
            let done = page.apply_connect_event(
                &json!({ "event": "failed", "message": "The other computer declined." }),
                cx,
            );
            assert!(done);
            assert!(page.hosts.attempt.is_none());
            assert_eq!(
                page.error.as_ref().map(|e| e.to_string()).as_deref(),
                Some("The other computer declined.")
            );
        })
        .unwrap();
}

#[gpui::test]
fn forgetting_a_computer_needs_a_confirmation(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let (mut wire, engine) = Wire::new();
    let _guard = wire.runtime.enter();
    let window = page(cx, Some(engine), None, Vec::new());
    window
        .update(cx, |page, _, cx| {
            page.fixture_hosts(Vec::new(), None, cx);
            page.hosts.confirm_forget = Some("h_studio".into());
            assert!(page.dismiss_on_escape(cx));
            assert!(page.hosts.confirm_forget.is_none());
            page.forget_host("h_studio".into(), cx);
        })
        .unwrap();
    let request = wire.next(cx).expect("RemoveRemoteHost");
    assert_eq!(request["method"], "RemoveRemoteHost");
    assert_eq!(request["params"]["hostId"], "h_studio");
}

#[gpui::test]
fn the_connect_form_lists_computers_found_nearby(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let (mut wire, engine) = Wire::new();
    let _guard = wire.runtime.enter();
    let window = page(cx, Some(engine), None, Vec::new());
    window
        .update(cx, |page, _, cx| page.open_connect_form(cx))
        .unwrap();
    let request = wire.next(cx).expect("WatchNearbyHosts");
    assert_eq!(request["method"], "WatchNearbyHosts");
    wire.item(
        &request,
        json!({ "hosts": [
            { "id": "h_studio", "name": "Studio", "fingerprint": "5be0-21d9-7c4a-e803",
              "addresses": ["10.0.0.2:28655"], "paired": false },
            { "id": "h_attic", "name": "Attic", "fingerprint": "7f3a-91c2-0b6e-d415",
              "addresses": ["10.0.0.3:28655"], "paired": true },
        ] }),
        cx,
    );
    window
        .update(cx, |page, _, _| {
            let names: Vec<&str> = page.hosts.nearby.iter().map(|h| h.name.as_str()).collect();
            assert_eq!(names, ["Studio"], "paired computers aren't offered");
        })
        .unwrap();

    // A code alone goes to the one computer found.
    type_into(&window, "7KQM-3XWD-9HTV", "", cx);
    window
        .update(cx, |page, _, cx| page.connect_host(cx))
        .unwrap();
    let request = wire.next(cx).expect("AddRemoteHost");
    assert_eq!(request["method"], "AddRemoteHost");
    assert_eq!(request["params"]["address"], "10.0.0.2:28655");

    window
        .update(cx, |page, _, cx| {
            page.cancel_connect(cx);
            page.hosts
                .address_input
                .update(cx, |input, cx| input.set_text(String::new(), cx));
            page.use_nearby(0, cx);
            assert_eq!(page.hosts.address_input.read(cx).text(), "10.0.0.2:28655");
        })
        .unwrap();
}

#[gpui::test]
fn a_failed_cancel_keeps_the_code_on_screen_and_says_so(cx: &mut gpui::TestAppContext) {
    let _dir = init(cx);
    let (mut wire, engine) = Wire::new();
    let _guard = wire.runtime.enter();
    let window = page(cx, Some(engine), Some(offer(NOW + 300)), Vec::new());
    window
        .update(cx, |page, _, cx| {
            page.cancel_pairing(cx);
            assert!(page.offer.is_none(), "Cancel clears the code at once");
        })
        .unwrap();
    let request = wire.next(cx).expect("CancelPairing");
    assert_eq!(request["method"], "CancelPairing");
    let reply = json!({ "id": request["id"], "err": "engine went away" }).to_string();
    let replies = wire.replies.clone();
    wire.runtime.block_on(async move {
        replies.send(reply).await.unwrap();
        tokio::task::yield_now().await;
    });
    cx.run_until_parked();
    window
        .update(cx, |page, _, cx| {
            assert_eq!(page.offer, Some(offer(NOW + 300)), "the live code is back");
            // Rendering moves the error into a toast.
            let shown: Vec<String> = page
                .error
                .iter()
                .map(|e| e.to_string())
                .chain(crate::toast::messages(cx).iter().map(|m| m.to_string()))
                .collect();
            assert!(
                shown
                    .iter()
                    .any(|m| m.starts_with("Couldn’t cancel pairing")),
                "{shown:?}"
            );
            assert!(
                !shown.iter().any(|m| m.contains("went away")),
                "no raw error"
            );
        })
        .unwrap();
}

#[test]
fn a_device_row_says_how_it_joined() {
    // Engines from before the account directory send no origin: paired.
    let old: PairedDevice = serde_json::from_value(serde_json::json!({
        "id": "a", "name": "Phone", "platform": "ios", "scopes": ["observe"],
        "createdAt": 1, "fingerprint": "aaaa-bbbb-cccc-dddd",
    }))
    .unwrap();
    assert!(!old.from_account());
    assert_eq!(old.origin_label(), "Paired with a code");
    let mut account = device("b", 0);
    account.origin = "account".into();
    account.kind = Some("phone".into());
    assert!(account.from_account());
    assert_eq!(account.origin_label(), "Signed in to Halterio");
}

#[gpui::test]
fn a_signed_in_computer_still_on_local_asks_for_the_restart(cx: &mut gpui::TestAppContext) {
    use halterio_proto::{AuthState, UserProfile, WorkspaceScope};
    let _dir = init(cx);
    let window = page(cx, None, None, Vec::new());
    let asks = |scope: WorkspaceScope, auth: AuthState, cx: &mut gpui::TestAppContext| {
        window
            .update(cx, |page, _, cx| {
                page.state.update(cx, |state, cx| {
                    state.workspace_scope = Some(scope);
                    state.auth = Some(auth);
                    cx.notify();
                });
                finish_sync::waits_for_restart(page.state.read(cx))
            })
            .unwrap()
    };
    let signed_in = AuthState::SignedIn {
        user: UserProfile {
            id: "user_1".into(),
            email: "ada@example.com".into(),
            name: None,
        },
        org_id: Some("org-1".into()),
    };
    assert!(!asks(WorkspaceScope::Local, AuthState::SignedOut, cx));
    assert!(!asks(WorkspaceScope::Synced, signed_in.clone(), cx));
    assert!(asks(WorkspaceScope::Local, signed_in, cx));

    // Its button only tells the shell, which owns the restart.
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let page = window.root(cx).unwrap();
    let _sub = cx.update(|cx| {
        let asked = asked.clone();
        cx.subscribe(&page, move |_, _: &FinishSync, _| {
            asked.set(asked.get() + 1)
        })
    });
    let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let bounds = cx
        .debug_bounds("remote-finish-sync")
        .expect("the prompt shows");
    cx.simulate_click(bounds.center(), gpui::Modifiers::default());
    assert_eq!(asked.get(), 1);
}
