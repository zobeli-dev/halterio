//! Cloud chats on GitHub repositories and on Cloud computers that aren't up
//! yet, with synthetic data and no engine. `HALTERIO_CLOUD_BOOT` picks the
//! scene:
//!
//! - `starting` / `waking`: a sent message under which the boot card waits
//!   for the Cloud computer ("Starting Cloud computer" for one being set up
//!   or not paired here, "Waking Cloud computer" for one that slept).
//! - `room`: a message to a Cloud session whose machine sleeps, while agents
//!   run as many machines as the person lets them.
//! - `picker`: the new chat's project picker with its GitHub section.
//! - `connect`: the same with GitHub not connected (one row to connect it).
//! - `run-on`: a GitHub repository picked; Run on lists the Cloud computers
//!   (asleep, being set up with no engine here yet, failed) and mutes the
//!   other computers.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `cloud-boot-<scene>.png` there and quits.
//!
//! `cargo run -p halterio-ui --example cloud-boot-fixture --features cloud-computers-fixture`
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, point, px, size};
use halterio_ui::*;
use std::time::Duration;

fn repo(name: &str, pushed_at: i64, private: bool) -> halterio_proto::GithubRepo {
    halterio_proto::GithubRepo {
        full_name: name.into(),
        clone_url: format!("https://github.com/{name}.git"),
        default_branch: "main".into(),
        private,
        description: None,
        pushed_at,
    }
}

fn main() {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let scene = std::env::var("HALTERIO_CLOUD_BOOT").unwrap_or_else(|_| "starting".into());
    let capture = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);
    match scene.as_str() {
        "picker" | "connect" => {
            // SAFETY: before the app (and any thread) starts.
            unsafe { std::env::set_var("HALTERIO_OPEN_PICKER", "project") };
        }
        "run-on" => unsafe {
            std::env::set_var("HALTERIO_OPEN_PICKER", "device");
            std::env::set_var("HALTERIO_FIXTURE_GITHUB_PICK", "zobeli/landing");
        },
        _ => {}
    }
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().to_path_buf();
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        gpui_tokio::init(cx);
        halterio_editor::init(cx);
        let settings = settings::UiSettings::default();
        settings::init(settings.clone(), data.clone(), cx);
        let fonts = typography::register_fonts(cx);
        typography::init(settings.ui_font_family.clone(), settings.ui_font_size,
            settings.terminal_font_family.clone(), settings.terminal_font_size,
            settings.code_font_family.clone(), settings.code_font_size, fonts, cx);
        theme_library::init(data.clone(), cx);
        appearance::init(
            if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                appearance::AppearanceMode::Light
            } else {
                appearance::AppearanceMode::Dark
            },
            settings.theme_selection, settings.accent, settings.surface, cx);
        history::init(settings.git_history_columns, settings.git_history_column_widths,
            settings.git_history_column_order, settings.git_history_author_display, cx);
        composer::init(cx, settings.composer_send_behavior);
        terminal::panel::init(cx);
        app_menus::init(cx);
        let scene = scene.clone();
        let state = cx.new(|_| {
            let mut s = state::AppState::new();
            s.connection = halterio_proto::view::ConnectionStatus::Ready;
            s.workspace_scope = Some(halterio_proto::WorkspaceScope::Synced);
            s.local_device_id = Some("local".into());
            s.devices = serde_json::from_value(serde_json::json!([
                {"id":"local","name":"Studio Mac","platform":"macos","lastSeenAt":null},
                {"id":"remote","name":"Build server","platform":"linux","lastSeenAt":null}
            ])).unwrap();
            s.auto_selected = true;
            s.chats_synced = true;
            s.spaces_synced = true;
            s.spaces = serde_json::from_value(serde_json::json!([
                {"id":"a","deviceId":"local","path":"/projects/anara","githubRepo":"anara/anara",
                 "gitDetected":true,"createdAt":"2026-09-15T00:00:00Z"},
                {"id":"b","deviceId":"remote","path":"/projects/fieldnotes","createdAt":"2026-09-15T00:00:00Z"}
            ])).unwrap();
            s.auth = Some(halterio_proto::AuthState::SignedIn {
                user: halterio_proto::UserProfile {
                    id: "u".into(),
                    email: "fixture@example.com".into(),
                    name: None,
                },
                org_id: Some("org".into()),
            });
            s.cloud_status = Some(halterio_proto::CloudStatus {
                state: halterio_proto::CloudState::Ready,
                device_id: Some("cloud-acct".into()),
                available: true,
                provider: Some(halterio_proto::CloudProviderState::Connected),
                ..Default::default()
            });
            if scene == "connect" {
                s.cloud_repos_error = Some(
                    "github_not_connected: GitHub isn't connected for this device — connect it in Settings → Cloud".into(),
                );
            } else {
                // anara/anara is a project already: no GitHub row for it.
                s.cloud_repos = Some(vec![
                    repo("anara/anara", 9, true),
                    repo("zobeli/landing", 8, true),
                    repo("zobeli/halterio-docs", 7, false),
                    repo("acme/billing-service", 5, true),
                    repo("acme/design-tokens", 3, false),
                ]);
            }
            let computer = |id: &str, name: &str, state: &str, device: Option<&str>| {
                halterio_proto::CloudComputer {
                    id: id.into(),
                    name: name.into(),
                    state: state.into(),
                    device_id: device.map(str::to_owned),
                    error: (state == "error").then(|| "the machine didn't boot".to_string()),
                    ..Default::default()
                }
            };
            let computers = match scene.as_str() {
                // One being set up, never paired with this Mac.
                "starting" => vec![computer("cc-1", "Cloud computer", "provisioning", None)],
                // One that idled to a stop.
                "waking" => vec![computer("cc-1", "Cloud computer", "stopped", Some("dev-cc-1"))],
                _ => vec![
                    computer("cc-1", "Cloud computer", "stopped", Some("dev-cc-1")),
                    computer("cc-2", "Cloud computer 2", "provisioning", None),
                    computer("cc-3", "Cloud computer 3", "error", Some("dev-cc-3")),
                ],
            };
            s.set_cloud_computers(&halterio_proto::CloudComputers {
                computers,
                available: true,
                ..Default::default()
            });
            if matches!(scene.as_str(), "starting" | "waking" | "room") {
                let chat_id = "chat-boot";
                s.chats = serde_json::from_value(serde_json::json!([{
                    "id": chat_id, "deviceId": if scene == "room" { "cloud-s1" } else { "dev-cc-1" }, "spaceId": null,
                    "title": "Fix the pricing page", "archived": false, "createdAt": "2026-11-11T10:00:00Z",
                    "config": {"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":null,"sandbox":"workspace-write"},
                }])).unwrap();
                s.selected_chat = Some(chat_id.into());
                s.push_echo(chat_id, halterio_doc::SessionMessageEntry {
                    id: "m1".into(),
                    role: halterio_doc::MessageRole::User,
                    parts: vec![halterio_doc::MessagePart::Text {
                        id: "t0".into(),
                        text: "The pricing page shows the old plans. Update it to the new ones.".into(),
                    }],
                    created_at: chrono::Utc::now().timestamp_millis(),
                    device_id: "local".into(),
                    status: None,
                    continuation_of: None,
                    duration_ms: None,
                });
                s.begin_pending_send(chat_id, "m1", chrono::Utc::now());
                if scene == "room" {
                    s.push_cloud_setup_echo(chat_id, "m1", chrono::Utc::now().timestamp_millis(), true);
                    return s;
                }
                let computer = if scene == "starting" { "cc-1" } else { "dev-cc-1" };
                let kind = s.cloud_boot_kind(computer).expect("the computer isn't up");
                s.cloud_boots.begin(chat_id, cloud_boot::CloudBoot {
                    computer: computer.into(),
                    kind,
                });
            }
            s
        });
        let boot = EngineBootConfig { data_dir: data, ipc_port: 0, edge_url: String::new(),
            edge_token: None, org_id: None, workos_client_id: None,
            default_harness: HarnessId::ClaudeCode };
        let window = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(960.))))),
            ..Default::default()
        }, |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))).unwrap();
        state.update(cx, |state, cx| {
            if scene == "room" {
                state.set_cloud_sessions(halterio_proto::CloudSessions {
                    sessions: vec![halterio_proto::CloudSession {
                        chat_id: "chat-boot".into(),
                        device_id: "cloud-s1".into(),
                        state: halterio_proto::CloudState::Sleeping,
                        waiting: Some("Agents may run 4 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, on the Cloud page of Settings.".into()),
                        ..Default::default()
                    }],
                    available: true,
                }, cx);
            }
            cx.notify();
        });
        cx.activate(true);
        let Some(dir) = capture.clone() else {
            return;
        };
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = std::fs::create_dir_all(&dir);
            let file = dir.join(format!("cloud-boot-{scene}.png"));
            let any: gpui::AnyWindowHandle = window.into();
            let saved = any
                .update(cx, |_, w, cx| {
                    w.draw(cx).clear();
                    w.render_to_image()
                        .ok()
                        .is_some_and(|image| image.save(&file).is_ok())
                })
                .unwrap_or(false);
            if !saved && std::env::var_os("DISPLAY").is_some() {
                let _ = std::process::Command::new("import")
                    .args(["-window", "root"])
                    .arg(&file)
                    .status();
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
