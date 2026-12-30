//! Settings → Remote access, isolated (docs/design/remote-control.md §6):
//! the listener on, three paired devices (one connected) and some activity.
//! No engine runs.
//!
//! `HALTERIO_REMOTE=<pending|offer|idle|revoke|access|all|all-on|hosts|connect|waiting|nearby|older-off>`
//! picks the state (default `pending`: a device that typed the code, waiting
//! for approval and the key check; `all-on`: bound to every interface;
//! `hosts`, `connect` and `waiting`: the computers this one controls, scrolled
//! to them, with the connect form open or waiting for approval; `nearby`: the open
//! form listing computers found on this network; `older-off`: "Allow older
//! Halterio apps" turned off); `HALTERIO_PALETTE_LIGHT`
//! the light appearance; `--capture <dir>` saves `remote-<state>.png` there
//! and quits; `HALTERIO_REMOTE_SCROLL=<px>` scrolls the page first.
//!
//! Account lock (one-connection-model.md §6): `lock-requests` (two devices
//! waiting to join), `lock-waiting` (this computer
//! waits for an approval; MacBook Pro or Pixel 9 can give it),
//! `lock-waiting-alone` (no device that could approve it), `lock-code`
//! (a recovery code just made), `lock-off`, and the confirmations to turn it
//! on (`lock-turn-on`, naming the devices that stay approved), turn it off
//! (`lock-turn-off`) and reset it (`lock-reset`). `lock-off-elsewhere`: the
//! account lists it as off and this computer keeps it on, and
//! `lock-reset-here` asks before resetting it on this computer.
//!
//! `lock-waiting-offline`: the only computer that could approve this one isn't connected.
//! `finish-sync`: signed in, and still on the local workspace until a restart.
//! `stay-local`: the same, for someone who chose to stay in Local.
//!
//! `account`: signed in, with "Delete account" at the end of the page (scroll
//! down to it).
//!
//! `cargo run -p halterio-ui --example remote-access-fixture --features remote-access-fixture`

use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_remote::audit::Event;
use halterio_ui::remote_access::{
    AuditEntry, OfferTicket, Outcome, PairedDevice, PairingView, PendingPairing, Presence,
    RemoteAccess, RemoteHost, Scope, Scopes, Status,
};
use halterio_ui::settings::remote_access::{Attempt, NearbyHost, RemoteAccessPage};
use halterio_ui::*;

const HOUR: u64 = 3600;

fn device(
    id: &str,
    name: &str,
    platform: &str,
    connections: usize,
    seen_ago: Option<u64>,
    now: u64,
) -> PairedDevice {
    PairedDevice {
        id: id.into(),
        name: name.into(),
        platform: platform.into(),
        scopes: remote_access::default_scopes(platform),
        created_at: now - 30 * 24 * HOUR,
        last_seen_at: seen_ago.map(|ago| now - ago),
        revoked: false,
        fingerprint: "c0de-4f1e-88a2-19b7".into(),
        connections,
        origin: "paired".into(),
        kind: None,
    }
}

fn audit(now: u64) -> Vec<AuditEntry> {
    let row = |ago: u64, device: &str, method: &str, outcome| {
        AuditEntry::call(now - ago, device, method, None, outcome)
    };
    let event = |ago: u64, device: &str, event| AuditEntry::event(now - ago, device, event);
    let iphone: std::net::IpAddr = "192.168.1.31".parse().unwrap();
    let mut refused = event(10, "rd_pixel", Event::RowRefused)
        .with_detail("message with a bad signature refused");
    refused.chat_id = Some("chat-1".into());
    vec![
        refused,
        row(20, "rd_iphone", "CloudComputerStart", Outcome::Ok),
        event(30, "rd_iphone", Event::AccessChanged).with_detail("observe, drive, review, cloud"),
        row(40, "rd_iphone", "QueueCommand", Outcome::Ok),
        event(60, "", Event::Blocked).with_address("192.168.1.77".parse().unwrap()),
        row(95, "rd_iphone", "WatchChats", Outcome::Ok),
        event(96, "rd_iphone", Event::Connected).with_address(iphone),
        row(100, "rd_iphone", "GetCheckoutDiff", Outcome::Ok),
        row(160, "rd_iphone", "OpenTerminal", Outcome::Denied),
        row(3 * HOUR, "rd_mac", "WriteWorkspaceFile", Outcome::Ok),
        row(3 * HOUR + 30, "rd_mac", "SwitchRef", Outcome::Error),
        row(3 * HOUR + 90, "rd_mac", "WatchSessions", Outcome::Ok),
        event(3 * HOUR + 95, "rd_mac", Event::AccessChanged)
            .with_detail("observe, drive, review, workspace, terminal"),
        row(50 * HOUR, "rd_pixel", "WatchChats", Outcome::Ok),
        row(80 * HOUR, "rd_ipad", "QueueCommand", Outcome::Ok),
    ]
}

/// Computers found on this network for the open Connect form.
fn nearby() -> Vec<NearbyHost> {
    let host = |id: &str, name: &str, address: &str| NearbyHost {
        id: id.into(),
        name: name.into(),
        addresses: vec![address.into()],
        paired: false,
    };
    vec![
        host("h_den", "Den Mac mini", "192.168.1.44:28655"),
        host("h_lab", "Lab workstation", "192.168.1.61:28655"),
    ]
}

fn hosts(now: u64) -> Vec<RemoteHost> {
    let host = |id: &str, name: &str, state: &str, address: Option<&str>, ago: u64| RemoteHost {
        id: id.into(),
        name: name.into(),
        fingerprint: "5be0-21d9-7c4a-e803".into(),
        addresses: vec!["192.168.1.44:28655".into()],
        scopes: Scopes::computer(),
        state: state.into(),
        address: address.map(str::to_string),
        last_connected_at: Some(now - ago),
        error: None,
    };
    vec![
        host(
            "h_studio",
            "Studio",
            "connected",
            Some("192.168.1.44:28655"),
            0,
        ),
        host("h_vps", "Build box", "offline", None, 5 * HOUR),
        host("h_old", "Old laptop", "revoked", None, 90 * HOUR),
    ]
}

fn attempt_shown(what: &str) -> bool {
    matches!(what, "hosts" | "connect" | "waiting" | "nearby")
}

struct Fixture {
    page: Entity<RemoteAccessPage>,
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .child(self.page.clone())
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let what = std::env::var("HALTERIO_REMOTE").unwrap_or_else(|_| "pending".into());
    let capture = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let settings = settings::UiSettings::default();
            settings::init(settings.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                settings.ui_font_family.clone(),
                settings.ui_font_size,
                settings.terminal_font_family.clone(),
                settings.terminal_font_size,
                settings.code_font_family.clone(),
                settings.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data.clone(), cx);
            appearance::init(
                if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                    appearance::AppearanceMode::Light
                } else {
                    appearance::AppearanceMode::Dark
                },
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.auth = matches!(what.as_str(), "account" | "finish-sync" | "stay-local").then(|| halterio_proto::AuthState::SignedIn {
                    user: halterio_proto::UserProfile {
                        id: "user_1".into(),
                        email: "ada@example.com".into(),
                        name: None,
                    },
                    org_id: Some("org_1".into()),
                });
                state.workspace_scope =
                    matches!(what.as_str(), "finish-sync" | "stay-local").then_some(halterio_proto::WorkspaceScope::Local);
                state
            });

            let now = remote_access::unix_now();
            let status = Status {
                enabled: true,
                bind: if what == "all-on" { "all" } else { "lan" }.into(),
                port: 28655,
                listening: true,
                addresses: vec![
                    "192.168.1.20:28655".into(),
                    "[fd12:3456:789a::20]:28655".into(),
                ],
                fingerprint: Some("7f3a-91c2-0b6e-d415".into()),
                tailnet: true,
                error: None,
                allow_older_apps: Some(what != "older-off"),
            };
            let mut devices = vec![
                device("rd_iphone", "iPhone 15", "ios", 1, Some(0), now),
                device("rd_mac", "Work MacBook", "macos", 0, Some(3 * HOUR), now),
                device("rd_pixel", "Pixel 8", "android", 0, Some(50 * HOUR), now),
                {
                    let mut ipad = device("rd_ipad", "Old iPad", "ipados", 0, Some(80 * HOUR), now);
                    ipad.revoked = true;
                    ipad
                },
            ];
            // The Mac and the phone came from the Halterio account
            // (one-connection-model.md §3): their kind's default scopes.
            devices[1].scopes = devices[1].scopes.with(Scope::Terminal);
            devices[1].origin = "account".into();
            devices[1].kind = Some("computer".into());
            // The phone may use Cloud (remote-control.md §5.3a).
            devices[0].scopes = devices[0].scopes.with(Scope::Cloud);
            devices[0].origin = "account".into();
            devices[0].kind = Some("phone".into());
            let presence: Vec<Presence> = devices
                .iter()
                .filter(|d| !d.revoked)
                .map(|d| Presence {
                    device_id: d.id.clone(),
                    name: d.name.clone(),
                    platform: d.platform.clone(),
                    connections: d.connections,
                    last_seen_at: d.last_seen_at,
                })
                .collect();
            let offer = OfferTicket {
                uri: "halterio://pair?v=1&d=8b0c2f4e-1d7a-4c39-9a51-2e6f0b7c9d13&n=Studio&k=q9H3f2LxV0mT8sYw1bN6cR4eK7uJ5aZ0pD2gF9hW3xE&s=Lr7Qm2Vt9Xc4Bn1Kz6Hs8Jd3Fw5Gy0Pa7Ue2Io4Mq1T&a=192.168.1.20:28655&e=1793000000".into(),
                code: "7KQM-3XWD-9HTV".into(),
                expires_at: now + 4 * 60 + 32,
            };
            let pending = PendingPairing {
                request_id: "pr_1".into(),
                via: "code".into(),
                name: "iPhone 16 Pro".into(),
                platform: "ios".into(),
                app_version: "1.0.2".into(),
                client_fingerprint: "e41b-07c9-5d2a-b36f".into(),
                suggested_scopes: [Scope::Observe, Scope::Drive, Scope::Review, Scope::Terminal]
                    .into_iter()
                    .collect::<Scopes>(),
                confirm_fingerprint: true,
                expires_at: now + 47,
            };
            let pairing = PairingView {
                pending: (what == "pending").then_some(pending),
                host_fingerprint: "7f3a-91c2-0b6e-d415".into(),
            };
            let offer = matches!(what.as_str(), "offer" | "pending").then_some(offer);
            let shown = what.clone();
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(1500.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let model = cx.new(|cx| {
                            let mut model =
                                RemoteAccess::fixture(state.clone(), status, presence, cx);
                            if let Some((lock, code)) = lock_state(&shown) {
                                model.fixture_lock(lock, code, cx);
                            }
                            model
                        });
                        let page = cx.new(|cx| {
                            let mut page = RemoteAccessPage::fixture(
                                state.clone(),
                                model.clone(),
                                offer,
                                pairing,
                                devices,
                                audit(now),
                                now,
                                cx,
                            );
                            page.fixture_show(&shown, cx);
                            page.set_local_by_choice(shown == "stay-local", cx);
                            match shown.as_str() {
                                "lock-turn-on" => page.fixture_lock_confirm("on", cx),
                                "lock-turn-off" => page.fixture_lock_confirm("off", cx),
                                "lock-reset" => page.fixture_lock_confirm("reset", cx),
                                "lock-reset-here" => page.fixture_lock_confirm("reset-here", cx),
                                _ => {}
                            }
                            let attempt = match shown.as_str() {
                                "connect" => Some(Attempt::Connecting),
                                "waiting" => Some(Attempt::Waiting {
                                    fingerprint: "5be0-21d9-7c4a-e803".into(),
                                    address: "192.168.1.44:28655".into(),
                                }),
                                _ => None,
                            };
                            page.fixture_hosts(hosts(now), attempt, cx);
                            if shown == "nearby" {
                                page.fixture_nearby(nearby(), cx);
                            }
                            if attempt_shown(&shown) {
                                page.fixture_scroll(700.0);
                            }
                            if let Some(y) = std::env::var("HALTERIO_REMOTE_SCROLL")
                                .ok()
                                .and_then(|y| y.parse().ok())
                            {
                                page.fixture_scroll(y);
                            }
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the Remote access fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let name = match std::env::var("HALTERIO_REMOTE_SCROLL") {
                    Ok(y) => format!("remote-{what}-{y}"),
                    Err(_) => format!("remote-{what}"),
                };
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(dir.join(format!("{name}.png"))).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}

/// The account lock for a `lock-*` state.
fn lock_state(what: &str) -> Option<(halterio_ui::account_lock::LockStatus, Option<String>)> {
    use halterio_ui::account_lock::{LockStatus, PendingDevice};
    let base = LockStatus {
        available: true,
        device_id: "mac-1".into(),
        devices: 4,
        ..LockStatus::default()
    };
    let on = LockStatus {
        enabled: true,
        approved: true,
        generation: 1,
        has_recovery_code: true,
        ..base.clone()
    };
    let lock = match what {
        "lock-requests" => LockStatus {
            pending: vec![
                PendingDevice {
                    device_id: "phone-1a2b".into(),
                    name: "Pixel 9".into(),
                    kind: "phone".into(),
                    platform: "android".into(),
                    join_code: "4821-0937-5512-6630".into(),
                    added_at: None,
                },
                PendingDevice {
                    device_id: "browser-77aa".into(),
                    name: "Chrome on Windows".into(),
                    kind: "browser".into(),
                    platform: "web".into(),
                    join_code: "0384-2291-7765-1408".into(),
                    added_at: None,
                },
            ],
            ..on
        },
        "lock-waiting" => LockStatus {
            enabled: true,
            join_code: Some("9061-4046-3567-8594".into()),
            approvers: vec![
                halterio_ui::account_lock::ApproverDevice {
                    device_id: "mac-9f".into(),
                    name: "MacBook Pro".into(),
                    kind: "computer".into(),
                    platform: "macos".into(),
                    offline: false,
                },
                halterio_ui::account_lock::ApproverDevice {
                    device_id: "phone-1a2b".into(),
                    name: "Pixel 9".into(),
                    kind: "phone".into(),
                    platform: "android".into(),
                    offline: false,
                },
            ],
            ..base.clone()
        },
        "lock-waiting-offline" => LockStatus {
            enabled: true,
            join_code: Some("9061-4046-3567-8594".into()),
            approvers: vec![halterio_ui::account_lock::ApproverDevice {
                device_id: "laptop-3c".into(),
                name: "Studio laptop".into(),
                kind: "computer".into(),
                platform: "windows".into(),
                offline: true,
            }],
            ..base.clone()
        },
        // No approved device that can sign: the recovery code is the way in.
        "lock-waiting-alone" => LockStatus {
            enabled: true,
            join_code: Some("9061-4046-3567-8594".into()),
            ..base
        },
        "lock-turn-on" => LockStatus {
            listed: vec![PendingDevice {
                device_id: "phone-1a2b".into(),
                name: "Pixel 9".into(),
                kind: "phone".into(),
                platform: "android".into(),
                join_code: "4821-0937-5512-6630".into(),
                added_at: None,
            }],
            ..base
        },
        "lock-off-elsewhere" | "lock-reset-here" => LockStatus {
            refused: Some("its signer isn't on the account".into()),
            off_refused: true,
            ..on
        },
        "lock-off" => base,
        "lock-code" | "lock-turn-off" | "lock-reset" => on,
        _ => return None,
    };
    let code = (what == "lock-code").then(|| "GJWC-XD5J-9GT7-C24X-VRKZ-XEC7".to_string());
    Some((lock, code))
}
