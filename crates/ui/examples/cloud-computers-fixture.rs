//! Settings → Cloud → Cloud computers (HC13): one behind the latest release
//! with "Update", one updating, one current, one stopped, at two providers.
//! With `--room`, one more can be added: the add row with its size menu
//! (`--open` shows the menu's rows, as `cloud-computers-sizes.png`). With
//! `--disk`, the third and fourth stopped 8 and 12 days ago: the note that
//! Boat deletes a stopped disk after 14 days, the second as a warning (HC5),
//! as `cloud-computers-disk.png`.
//! With `--sandboxes`, the Sandboxes card under them: how many run at once and
//! who may use sandboxes (Cloud sandboxes), saved as
//! `cloud-computers-sandboxes.png`.
//!
//! cargo run -p halterio-ui --example cloud-computers-fixture \
//!   --features cloud-computers-fixture -- [--room [--open]] [--disk] --capture <dir>
use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_proto::{CloudComputer, CloudComputers};
use halterio_ui::*;

fn computer(n: u32, state: &str, machine: &str, version: Option<&str>) -> CloudComputer {
    CloudComputer {
        id: format!("cc-{n}"),
        name: if n == 1 {
            "Cloud computer".into()
        } else {
            format!("Cloud computer {n}")
        },
        state: state.into(),
        machine: machine.into(),
        created_at: i64::from(n),
        device_id: Some(format!("dev-cc-{n}")),
        address: Some(format!("wss://bx_{n}-28655.on.boat.dev")),
        version: version.map(str::to_owned),
        // The third is at a provider that never deletes a stopped machine.
        provider: Some(if n == 3 { "sprites" } else { "boat" }.into()),
        connection_id: Some(if n == 3 { "cx-2" } else { "cx-1" }.into()),
        sign_ins: false,
        stopped_disk_days: (n != 3).then_some(14),
        ..Default::default()
    }
}

/// Boat, with its sizes, and Fly.io Sprites.
fn providers() -> halterio_proto::CloudProviders {
    let provider = |id: &str, name: &str| {
        serde_json::json!({
            "id": id, "name": name, "uses": ["computers", "sandboxes"], "connect": ["key"],
            "about": "Linux computers that sleep when nothing runs on them.",
        })
    };
    serde_json::from_value(serde_json::json!({
        "providers": [provider("boat", "Boat"), provider("sprites", "Fly.io Sprites")],
        "connections": [
            {
                "id": "cx-1", "provider": "boat", "account": "ada@example.com",
                "status": "connected", "computers": 3, "machines": [
                    {"id": "default", "vcpu": 4, "memoryGb": 8, "rate": 1, "price": "$0.036 an hour"},
                    {"id": "large", "vcpu": 8, "memoryGb": 16, "rate": 2, "price": "$0.072 an hour"},
                    {"id": "xlarge", "vcpu": 16, "memoryGb": 32, "rate": 5.56, "price": "$0.20 an hour"},
                ],
            },
            {
                "id": "cx-2", "provider": "sprites", "account": "ada@example.com",
                "status": "connected", "computers": 1, "machines": [
                    {"id": "default", "vcpu": 8, "memoryGb": 16, "rate": 1},
                ],
            },
        ],
        "defaults": {"computers": "cx-1", "sandboxes": "cx-1"},
        "available": true,
    }))
    .unwrap()
}

struct Fixture {
    page: Entity<settings::cloud::CloudPage>,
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
    let room = std::env::args().any(|arg| arg == "--room");
    let open = std::env::args().any(|arg| arg == "--open");
    let disk = std::env::args().any(|arg| arg == "--disk");
    let sandboxes = std::env::args().any(|arg| arg == "--sandboxes");
    let days_ago = |days: i64| Some(chrono::Utc::now().timestamp_millis() - days * 86_400_000 - 3_600_000);
    let (computers, limit) = if room { (1, 2) } else { (4, 4) };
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
            let state = cx.new(|_| state::AppState::new());
            state.update(cx, |state, cx| state.set_cloud_providers(providers(), cx));
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(if sandboxes { 1250. } else { 700. })),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let page = cx.new(|cx| {
                            let mut page = settings::cloud::CloudPage::new(state, cx);
                            page.fixture_computers(
                                CloudComputers {
                                    computers: vec![
                                        computer(1, "ready", "default", Some("0.4.0")),
                                        computer(2, "updating", "large", Some("0.4.0")),
                                        if disk {
                                            CloudComputer {
                                                stopped_at: days_ago(8),
                                                provider: Some("boat".into()),
                                                connection_id: Some("cx-1".into()),
                                                stopped_disk_days: Some(14),
                                                ..computer(3, "stopped", "default", Some("0.5.0"))
                                            }
                                        } else {
                                            computer(3, "ready", "default", Some("0.5.0"))
                                        },
                                        CloudComputer {
                                            stopped_at: if disk { days_ago(12) } else { None },
                                            ..computer(4, "stopped", "default", Some("0.4.0"))
                                        },
                                    ]
                                    .into_iter()
                                    .take(computers)
                                    .collect(),
                                    limit,
                                    machines: serde_json::from_value(serde_json::json!([
                                        {"id": "default", "vcpu": 4, "memoryGb": 8},
                                        {"id": "large", "vcpu": 8, "memoryGb": 16},
                                        {"id": "xlarge", "vcpu": 16, "memoryGb": 32},
                                    ]))
                                    .unwrap(),
                                    latest_version: Some("0.5.0".into()),
                                    available: true,
                                    ..Default::default()
                                },
                                vec![
                                    ("dev-cc-1".into(), "connected".into()),
                                    ("dev-cc-2".into(), "offline".into()),
                                    ("dev-cc-3".into(), "connected".into()),
                                    ("dev-cc-4".into(), "offline".into()),
                                ],
                                cx,
                            );
                            // The first has no Claude sign-in; the third does.
                            page.fixture_claude_signed_in("dev-cc-1", false, cx);
                            page.fixture_claude_signed_in("dev-cc-3", true, cx);
                            if open {
                                page.fixture_open_sizes(cx);
                            }
                            if disk || sandboxes {
                                page.fixture_scroll_end(cx);
                            }
                            if sandboxes {
                                use halterio_proto::cloud_sandbox::{
                                    CloudSandboxList, CloudSandboxSettings,
                                };
                                page.fixture_sandboxes(
                                    CloudSandboxList {
                                        limit: 16,
                                        session_limit: 8,
                                        running: 1,
                                        available: true,
                                        ..Default::default()
                                    },
                                    vec![
                                        (
                                            "dev-cc-1".into(),
                                            CloudSandboxSettings {
                                                enabled: true,
                                                local_sessions: false,
                                            },
                                        ),
                                        (
                                            String::new(),
                                            CloudSandboxSettings {
                                                enabled: true,
                                                local_sessions: false,
                                            },
                                        ),
                                    ],
                                    cx,
                                );
                            }
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the Cloud computers fixture");
            if capture.is_none() {
                cx.activate(true);
            }
            if let Some(dir) = capture.clone() {
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            let name = if sandboxes {
                                "cloud-computers-sandboxes"
                            } else if open {
                                "cloud-computers-sizes"
                            } else if disk {
                                "cloud-computers-disk"
                            } else {
                                "cloud-computers"
                            };
                            let light = if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                                "-light"
                            } else {
                                ""
                            };
                            image.save(dir.join(format!("{name}{light}.png"))).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}
