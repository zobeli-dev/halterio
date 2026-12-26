//! Settings → Cloud → Cloud provider (docs/design/cloud-providers.md), and
//! what the composer says when a send to Cloud needs one. `--state` picks it:
//!
//! - `none` (the default): nothing connected, a row per provider.
//! - `connect` (sign in or paste a key), `key` (a provider that takes a key
//!   only), `waiting` (its page is open), `rejected` (the key was refused).
//! - `connected`, `several` (two, with the default picks and the ones left),
//!   `reconnect`, `refused` (it said no: its billing page).
//! - `disconnect` (nothing left there), `disconnect-machines` (some left),
//!   `disconnect-uncounted` (refused for some the page doesn't count).
//! - `connect-other` (another account while machines are left in this one),
//!   `unoffered` (no provider to connect: only what is there from before).
//! - How agents use Cloud, at the end of the page: `use-any` (as many as they
//!   need), `use-maximum` (a maximum set, its new number typed), `use-invalid`
//!   (a number that can't be), `use-never` (no warning, nothing stops, and
//!   what a provider does all the same), `use-open` (a select open),
//!   `use-warning` (many run: under Add), `use-old` (an edge from before the
//!   setting), `use-toast` (the toast that says it once).
//! - `send-first-many` (the first Cloud computer while many machines run),
//!   `send-unoffered`, `send-connect`, `send-first`, `send-reconnect`, `send-refused`: the
//!   composer's notices.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance. `--capture <dir>`
//! saves `<state>.png` (`-light`) there and quits: every state, one after the
//! other, unless `--state` names one. No engine runs.
//!
//! `cargo run -p halterio-ui --example cloud-provider-fixture --features cloud-provider-fixture`
use gpui::{
    AnyView, App, AppContext, Bounds, Context, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_proto::cloud_sandbox::{CloudSandboxList, CloudSandboxSettings};
use halterio_proto::{
    CloudComputer, CloudComputers, CloudProviderState, CloudProviderStatus, CloudProviders,
    CloudState, CloudStatus, CloudUse,
};
use halterio_ui::*;
use serde_json::{Value, json};

const STATES: [&str; 28] = [
    "none",
    "connect",
    "key",
    "waiting",
    "rejected",
    "connected",
    "several",
    "reconnect",
    "refused",
    "disconnect",
    "disconnect-machines",
    "disconnect-uncounted",
    "connect-other",
    "unoffered",
    "send-unoffered",
    "send-connect",
    "send-first",
    "send-reconnect",
    "send-refused",
    "send-first-many",
    "use-any",
    "use-maximum",
    "use-invalid",
    "use-never",
    "use-open",
    "use-warning",
    "use-old",
    "use-toast",
];

const MANY: &str = "9 machines are running in your Boat account. Boat bills you for each one.";

/// How agents use Cloud in state `name`; `None` at an older edge.
fn agents_use(name: &str) -> Option<CloudUse> {
    let many = matches!(name, "use-warning" | "use-toast" | "send-first-many");
    let set = CloudUse {
        running: Some(if many { 9 } else { 3 }),
        warning: many.then(|| MANY.into()),
        provider_sign_ins: Some(name != "use-never"),
        ..Default::default()
    };
    Some(match name {
        "use-old" | "unoffered" => return None,
        "use-maximum" | "use-invalid" => CloudUse {
            max_running: Some(4),
            warn_at: Some(3),
            // Set in another app, to a number that isn't in the list.
            sandbox_idle_minutes: Some(45),
            ..set
        },
        "use-never" => CloudUse {
            warn_at: None,
            computer_idle_minutes: None,
            sandbox_idle_minutes: None,
            delete_stopped_days: None,
            note: Some("Your Boat account stops every machine after a while. Halterio keeps putting that off, but can’t rule it out. Boat deletes a stopped machine after 14 days.".into()),
            ..set
        },
        _ => set,
    })
}

struct Fixture {
    view: AnyView,
    composer: bool,
}

impl Render for Fixture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(if self.composer {
                theme.surface
            } else {
                theme.bg
            })
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .when(self.composer, |el| el.flex().flex_col().justify_end())
            .child(self.view.clone())
            .children(toast::render_toaster(window, &[], cx))
    }
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

/// A connection with `computers` and `sandboxes` in it.
fn connection(provider: &str, computers: u32, sandboxes: u32) -> Value {
    let machines = match provider {
        "boat" => json!([
            {"id": "small", "vcpu": 2, "memoryGb": 4, "rate": 1, "price": "$0.018 an hour"},
            {"id": "default", "vcpu": 4, "memoryGb": 8, "rate": 1, "price": "$0.036 an hour"},
            {"id": "large", "vcpu": 8, "memoryGb": 16, "rate": 1, "price": "$0.072 an hour"},
            {"id": "xlarge", "vcpu": 16, "memoryGb": 32, "rate": 1, "price": "$0.20 an hour"},
        ]),
        _ => json!([{"id": "default", "vcpu": 8, "memoryGb": 16, "rate": 1}]),
    };
    json!({
        "id": format!("cx-{provider}"), "provider": provider, "account": "ada@example.com",
        "kind": if provider == "boat" { "browser" } else { "key" },
        "status": "connected", "connectedAt": 1_766_400_000_000_i64,
        "computers": computers, "sandboxes": sandboxes, "machines": machines,
    })
}

fn providers(name: &str) -> CloudProviders {
    if name == "unoffered" {
        return CloudProviders::default().from_edge();
    }
    let mut boat = connection("boat", 1, 2);
    let connections = match name {
        "connected" | "send-refused" | "disconnect-machines" | "connect-other" => vec![boat],
        name if name.starts_with("use-") => vec![boat],
        "disconnect" | "disconnect-uncounted" | "send-first" | "send-first-many" => {
            vec![connection("boat", 0, 0)]
        }
        "several" => vec![boat, connection("sprites", 0, 1)],
        "reconnect" | "send-reconnect" => {
            boat["status"] = "needsReconnect".into();
            vec![boat]
        }
        "refused" => {
            boat["problem"] = "Boat can’t start machines: your trial ended.".into();
            vec![boat]
        }
        _ => Vec::new(),
    };
    let first = connections
        .first()
        .map(|connection| connection["id"].clone());
    let info = |id: &str, name: &str, uses: &[&str], connect: &[&str], about: &str, cost: &str| {
        json!({
            "id": id, "name": name, "uses": uses, "connect": connect, "about": about,
            "costNote": cost, "keyUrl": format!("https://{id}.example/keys"),
            "billingUrl": format!("https://{id}.example/billing"),
        })
    };
    let both: &[&str] = &["computers", "sandboxes"];
    let mut offered = vec![
        info(
            "boat",
            "Boat",
            both,
            &["browser", "key"],
            "Linux machines that sleep when idle. Leave Personal ticked at Boat’s sign-in.",
            "From $20 a month at Boat.",
        ),
        info(
            "sprites",
            "Fly.io Sprites",
            both,
            &["key"],
            "Linux machines that sleep cheaply, in the US East.",
            "Pay for what you use at Fly.io.",
        ),
        info(
            "railway",
            "Railway",
            &["sandboxes"],
            &["browser", "key"],
            "Machines beside the rest of your Railway projects.",
            "From $5 a month at Railway.",
        ),
    ];
    offered[0]["keyHint"] =
        "Allow: create, read, update, stop, resume, delete, exec, host, desktop, snapshot read and account read."
            .into();
    offered[0]["keyPlaceholder"] = "boat_…".into();
    offered[0]["agentsUrl"] = "https://boat.example/agents".into();
    offered[0]["agentsHint"] =
        "At Boat, sign in to them under Personal, and leave “Safe for third parties” off in your environment.".into();
    serde_json::from_value(json!({
        "providers": offered,
        "connections": connections,
        "defaults": {"computers": first, "sandboxes": first},
        "available": true,
    }))
    .unwrap()
}

fn state(name: &str, cx: &mut App) -> gpui::Entity<state::AppState> {
    let list = providers(name);
    let provider = match list.connections.first() {
        None => CloudProviderState::None,
        Some(connection) if connection.status == CloudProviderStatus::Connected => {
            CloudProviderState::Connected
        }
        Some(_) => CloudProviderState::NeedsReconnect,
    };
    let state = cx.new(|_| {
        let mut state = state::AppState::new();
        state.local_device_id = Some("mac".into());
        state.devices = serde_json::from_value(json!([
            {"id": "mac", "name": "Studio", "platform": "macos", "lastSeenAt": null},
        ]))
        .unwrap();
        state.spaces = serde_json::from_value(json!([{
            "id": "app", "deviceId": "mac", "path": "/code/app", "gitDetected": true,
            "githubRepo": "acme/app", "createdAt": "2026-11-11T00:00:00Z",
        }]))
        .unwrap();
        state.selected_space = Some("app".into());
        state.auth = Some(halterio_proto::AuthState::SignedIn {
            user: halterio_proto::UserProfile {
                id: "u".into(),
                email: "ada@example.com".into(),
                name: Some("Ada".into()),
            },
            org_id: Some("org".into()),
        });
        state.cloud_status = Some(CloudStatus {
            state: CloudState::Ready,
            device_id: Some("cloud-acct".into()),
            available: provider != CloudProviderState::None || name == "unoffered",
            provider: Some(provider),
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
        state.set_cloud_computers(&computers(name));
        if name != "use-toast" {
            state.cloud_use = agents_use(name);
        }
        state
    });
    state.update(cx, |state, cx| {
        state.set_cloud_providers(list, cx);
        if name == "use-toast" {
            state.set_cloud_use(agents_use(name), cx);
        }
    });
    state
}

/// The one Cloud computer, in the states where the provider has one.
fn computers(name: &str) -> CloudComputers {
    let has_one = matches!(
        name,
        "connected"
            | "several"
            | "reconnect"
            | "refused"
            | "disconnect-machines"
            | "connect-other"
            | "unoffered"
            | "send-reconnect"
            | "send-refused"
    ) || name.starts_with("use-");
    let asleep = matches!(name, "reconnect" | "refused" | "send-reconnect");
    CloudComputers {
        computers: has_one
            .then(|| CloudComputer {
                id: "cc-1".into(),
                name: "Cloud computer".into(),
                state: if asleep { "stopped" } else { "ready" }.into(),
                machine: "default".into(),
                created_at: 1,
                device_id: Some("dev-cc-1".into()),
                version: Some("0.12.0".into()),
                provider: Some("boat".into()),
                // One from before cloud providers has none.
                connection_id: (name != "unoffered").then(|| "cx-boat".into()),
                stopped_disk_days: Some(14),
                ..Default::default()
            })
            .into_iter()
            .collect(),
        limit: if agents_use(name).is_some() { 1000 } else { 4 },
        r#use: agents_use(name),
        // Boat's "small" can't be a Cloud computer.
        machines: serde_json::from_value(json!([
            {"id": "default", "vcpu": 4, "memoryGb": 8, "rate": 1},
            {"id": "large", "vcpu": 8, "memoryGb": 16, "rate": 1},
            {"id": "xlarge", "vcpu": 16, "memoryGb": 32, "rate": 1},
        ]))
        .unwrap(),
        latest_version: Some("0.12.0".into()),
        available: true,
    }
}

fn sandboxes(name: &str) -> CloudSandboxList {
    let set = agents_use(name);
    CloudSandboxList {
        limit: if set.is_some() { 1000 } else { 16 },
        session_limit: if set.is_some() { 1000 } else { 8 },
        running: 2,
        r#use: set,
        available: true,
        ..Default::default()
    }
}

/// The Cloud computer's agents may use sandboxes, this computer's may not.
fn switches() -> Vec<(String, CloudSandboxSettings)> {
    let settings = CloudSandboxSettings {
        enabled: true,
        local_sessions: false,
    };
    vec![("dev-cc-1".into(), settings), (String::new(), settings)]
}

/// The page or the composer, in state `name`.
fn view(name: &str, cx: &mut App) -> Fixture {
    let state = state(name, cx);
    if name.starts_with("send-") {
        let failure = (name == "send-refused").then_some(
            "Couldn’t send: Your cloud provider said no: Boat: your trial ended. Add a card at Boat.",
        );
        let composer = cx.new(|cx| composer::Composer::new(state.clone(), cx));
        let unoffered = name == "send-unoffered";
        let sender = composer.clone();
        // Once the composer watches the app's state, so it follows the change.
        cx.defer(move |cx| {
            if unoffered {
                // A project that lives on Cloud, with no provider to connect.
                state.update(cx, |state, cx| {
                    state.spaces[0].id = "cloud-app".into();
                    state.spaces[0].device_id = "cloud-account".into();
                    state.selected_space = Some("cloud-app".into());
                    state.set_cloud_providers(CloudProviders::default().from_edge(), cx);
                });
            }
            cx.defer(move |cx| {
                sender.update(cx, |composer, cx| {
                    composer.fixture_cloud_send("Fix the flaky checkout test", failure, cx)
                })
            });
        });
        return Fixture {
            view: composer.into(),
            composer: true,
        };
    }
    let page = cx.new(|cx| settings::cloud::CloudPage::new(state, cx));
    page.update(cx, |page, cx| {
        let paired = vec![("dev-cc-1".into(), "connected".into())];
        page.fixture_computers(computers(name), paired, cx);
        if name.starts_with("use-") {
            page.fixture_sandboxes(sandboxes(name), switches(), cx);
            // The section is under the others; the warning is under Add.
            if !matches!(name, "use-warning" | "use-toast") {
                page.fixture_scroll_end(cx);
            }
        }
        match name {
            "connect" => page.fixture_connect("boat", false, None, cx),
            "key" => page.fixture_connect("sprites", false, None, cx),
            "waiting" => page.fixture_connect("boat", true, None, cx),
            "rejected" => page.fixture_connect(
                "boat",
                false,
                Some("Couldn’t connect it: Boat refused this key. It needs: host, desktop."),
                cx,
            ),
            "connect-other" => page.fixture_connect(
                "boat",
                false,
                Some("Couldn’t connect it. Halterio still has machines in your Boat account. Delete them first, or disconnect and keep them there: running ones keep running, and Boat bills you for them."),
                cx,
            ),
            "several" => page.fixture_more_providers(cx),
            "disconnect" | "disconnect-machines" => page.fixture_disconnect("boat", cx),
            "disconnect-uncounted" => page.fixture_machines_left("boat", cx),
            "use-maximum" => page.fixture_type_maximum("6", cx),
            "use-invalid" => page.fixture_type_maximum("0", cx),
            "use-open" => page.fixture_open_use(cx),
            _ => {}
        }
    });
    Fixture {
        view: page.into(),
        composer: false,
    }
}

fn window_size(name: &str) -> gpui::Size<gpui::Pixels> {
    if name.starts_with("send-") {
        size(px(820.), px(420.))
    } else {
        size(px(900.), px(1120.))
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let capture = argument("--capture").map(std::path::PathBuf::from);
    let names = match argument("--state") {
        Some(name) => vec![name],
        None if capture.is_some() => STATES.into_iter().map(str::to_owned).collect(),
        None => vec!["none".into()],
    };
    let light = std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some();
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
                if light {
                    appearance::AppearanceMode::Light
                } else {
                    appearance::AppearanceMode::Dark
                },
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            history::init(
                settings.git_history_columns,
                settings.git_history_column_widths,
                settings.git_history_column_order,
                settings.git_history_author_display,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            app_menus::init(cx);
            let open = |name: &str, cx: &mut App| {
                let first = view(name, cx);
                cx.open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            window_size(name),
                        ))),
                        // A capture leaves the keyboard where it is.
                        focus: capture.is_none(),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|_| first),
                )
                .expect("open the cloud provider fixture")
            };
            let window = open(&names[0], cx);
            let Some(dir) = capture.clone() else {
                cx.activate(true);
                cx.on_window_closed(|cx, _| cx.quit()).detach();
                return;
            };
            cx.spawn(async move |cx| {
                std::fs::create_dir_all(&dir).ok();
                for name in names {
                    window
                        .update(cx, |fixture, window, cx| {
                            *fixture = view(&name, cx);
                            window.resize(window_size(&name));
                            cx.notify();
                        })
                        .ok();
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1200))
                        .await;
                    // Not through the root view: drawing updates it.
                    let window: gpui::AnyWindowHandle = window.into();
                    window
                        .update(cx, |_, window, cx| {
                            window.draw(cx).clear();
                            if let Ok(image) = window.render_to_image() {
                                let suffix = if light { "-light" } else { "" };
                                image.save(dir.join(format!("{name}{suffix}.png"))).ok();
                            }
                        })
                        .ok();
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    Ok(())
}
