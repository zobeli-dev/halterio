//! Settings → Devices, isolated: this Mac, a Studio that's online, a Mac mini
//! last seen yesterday (the two online ones with their CPU, memory and disk
//! line, plan item T16), and the Mesh switches (docs/design/mesh.md, M3) with
//! the Mac mini kept from agents. `HALTERIO_MESH_OFF` turns Mesh off;
//! `HALTERIO_WSL` shows the WSL section (docs/design/wsl.md) with a distro in
//! each state, in place of Mesh; `HALTERIO_UPDATES` fills the Updates section
//! (plan item T15) and adds a headless Linux build box, in place of Mesh, and
//! `HALTERIO_UPDATES_CONFIRM` also shows the question "Update all" asks while
//! a session runs there; `HALTERIO_SSH` gives Studio the SSH host
//! `me@studio` (T13), `HALTERIO_SSH=dialog` opens Studio's SSH host dialog,
//! `HALTERIO_SSH=error` the Mac mini's after a refused host;
//! `HALTERIO_PALETTE_LIGHT` the light appearance; `--capture <dir>`
//! saves `devices.png` (`devices-mesh-off.png`, `devices-wsl.png`) there and
//! quits. No engine runs.
//!
//! `cargo run -p halterio-ui --example devices-settings-fixture --features devices-settings-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_proto::mesh::MeshSettings;
use halterio_ui::*;

fn device(id: &str, name: &str, hours_ago: i64) -> halterio_proto::Device {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "name": name,
        "platform": "macos",
        "version": "0.3.0",
        "lastSeenAt": chrono::Utc::now() - chrono::TimeDelta::hours(hours_ago),
    }))
    .unwrap()
}

/// One distro in each state the section shows.
fn wsl_distros() -> settings::wsl::WslOverview {
    serde_json::from_value(serde_json::json!({
        "available": true,
        "distros": [
            {"name": "Ubuntu-24.04", "isDefault": true, "state": "running", "version": 2,
             "enabled": true, "status": "connected", "hostId": "dev-wsl"},
            {"name": "Debian", "state": "running", "version": 2,
             "enabled": true, "status": "installing"},
            {"name": "Fedora", "state": "stopped", "version": 2,
             "enabled": true, "status": "error",
             "error": "the engine in Fedora didn't answer on 127.0.0.1:52811: connection refused"},
            {"name": "Alpine", "state": "stopped", "version": 1,
             "enabled": false, "status": "off"},
        ],
    }))
    .unwrap()
}

/// A resource line as the engines would make it (T16).
fn figures(
    cores: u32,
    cpu: f64,
    used_gb: f64,
    total_gb: f64,
    free_gb: f64,
    halterio_mb: f64,
) -> settings::device_resources::Figures {
    use halterio_engine::machine_usage::{DiskTotals, MemoryTotals};
    let gb = |v: f64| (v * 1e9) as u64;
    settings::device_resources::Figures {
        cores: Some(cores),
        cpu_percent: Some(cpu),
        load: None,
        memory: Some(MemoryTotals {
            total_bytes: gb(total_gb),
            available_bytes: gb(total_gb - used_gb),
        }),
        disk: Some(DiskTotals {
            total_bytes: gb(1000.0),
            free_bytes: gb(free_gb),
        }),
        halterio_bytes: Some((halterio_mb * 1e6) as u64),
    }
}

/// An app version as an engine's `UpdateStatus` would report it (T15).
fn app(current: &str, latest: &str, remote_apply: bool) -> halterio_update::UpdateStatus {
    serde_json::from_value(serde_json::json!({
        "currentVersion": current,
        "latestVersion": latest,
        "updateAvailable": current != latest,
        "checkedAt": 1,
        "remoteApply": remote_apply,
    }))
    .unwrap()
}

/// An agent's update row as `WatchHarnessUpdates` would send it (T15).
fn agent(
    harness: &str,
    installed: &str,
    latest: &str,
    phase: &str,
) -> halterio_proto::HarnessUpdateStatus {
    serde_json::from_value(serde_json::json!({
        "harness": harness,
        "installedVersion": installed,
        "latestVersion": latest,
        "phase": phase,
        "canApply": true,
    }))
    .unwrap()
}

/// The page over the app's background, as Settings shows it.
struct Fixture {
    page: Entity<settings::devices::DevicesPage>,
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
    let mesh_off = std::env::var_os("HALTERIO_MESH_OFF").is_some();
    let wsl = std::env::var_os("HALTERIO_WSL").is_some();
    let updates = std::env::var_os("HALTERIO_UPDATES").is_some();
    let confirm = std::env::var_os("HALTERIO_UPDATES_CONFIRM").is_some();
    let ssh = std::env::var("HALTERIO_SSH").ok();
    let capture = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let mut settings = settings::UiSettings::default();
            if ssh.is_some() {
                settings
                    .ssh_hosts
                    .insert("dev-studio".into(), "me@studio".into());
            }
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
                let mut s = state::AppState::new();
                s.local_device_id = Some("dev-laptop".into());
                s.devices = vec![
                    device("dev-laptop", "MacBook Pro", 0),
                    device("dev-studio", "Studio", 0),
                    device("dev-mini", "Mac mini", 26),
                ];
                if updates {
                    let mut build = device("dev-build", "Build box", 0);
                    build.platform = "linux".into();
                    s.devices.push(build);
                }
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(if updates { 1180. } else { 900. })),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let page = cx.new(|cx| {
                            let mut page = settings::devices::DevicesPage::new(state, cx);
                            // WSL and Updates modes leave Mesh out, so their
                            // section fits.
                            if !wsl && !updates {
                                page.fixture_mesh(
                                    MeshSettings {
                                        agents: !mesh_off,
                                        refusing: vec!["dev-mini".into()],
                                    },
                                    cx,
                                );
                            }
                            if wsl {
                                page.wsl_section().update(cx, |section, cx| {
                                    section.fixture_overview(wsl_distros(), cx)
                                });
                            }
                            if updates {
                                page.updates().update(cx, |section, cx| {
                                    section.fixture(
                                        "dev-laptop",
                                        Some(app("0.3.0", "0.3.1", false)),
                                        vec![agent("claude-code", "2.0.30", "2.0.31", "available")],
                                        None,
                                        cx,
                                    );
                                    section.fixture(
                                        "dev-studio",
                                        Some(app("0.3.0", "0.3.1", false)),
                                        vec![agent("codex", "0.61.0", "0.62.0", "waiting-for-idle")],
                                        None,
                                        cx,
                                    );
                                    section.fixture(
                                        "dev-build",
                                        Some(app("0.3.0", "0.3.1", true)),
                                        vec![
                                            agent("claude-code", "2.0.30", "2.0.31", "available"),
                                            agent("codex", "0.61.0", "0.62.0", "updated"),
                                        ],
                                        (!confirm).then_some(
                                            settings::device_updates::Outcome::Done {
                                                agents: 1,
                                                waiting: 0,
                                                app: None,
                                                held: true,
                                            },
                                        ),
                                        cx,
                                    );
                                    if confirm {
                                        section.fixture_confirm(vec!["dev-build".into()], cx);
                                    }
                                });
                            }
                            page.resources().update(cx, |resources, cx| {
                                resources.fixture(
                                    "dev-laptop",
                                    figures(12, 8.4, 21.3, 36.0, 412.0, 612.0),
                                    cx,
                                );
                                resources.fixture(
                                    "dev-studio",
                                    figures(24, 63.0, 88.1, 128.0, 1.9, 2140.0),
                                    cx,
                                );
                            });
                            match ssh.as_deref() {
                                Some("dialog") => page.open_ssh_host("dev-studio".into(), cx),
                                Some("error") => {
                                    page.open_ssh_host("dev-mini".into(), cx);
                                    page.fixture_submit_ssh_host("-oProxyCommand=calc", cx);
                                }
                                _ => {}
                            }
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the Devices fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let name = if updates {
                    "devices-updates"
                } else if wsl {
                    "devices-wsl"
                } else if mesh_off {
                    "devices-mesh-off"
                } else {
                    "devices"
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
