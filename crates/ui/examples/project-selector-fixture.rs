//! Native project selector review fixture, with isolated synthetic data.
//! Run under a desktop/Xvfb, then click the sidebar's "All projects" selector.
//! HALTERIO_FIXTURE_PROJECT=<space id> starts the new-session canvas on that project;
//! HALTERIO_FIXTURE_CANVAS_PANELS opens the canvas's side pane and explorer.
//! HALTERIO_FIXTURE_SESSION_CARD widens the window so the canvas session card docks.
//! HALTERIO_FIXTURE_CLOUD=<n> signs in with Cloud on, project "a" reaching its
//! repository, and n Cloud computers (0 shows the "add one" row); with
//! HALTERIO_OPEN_PICKER=device the device menu opens on its Cloud rows (HC11);
//! HALTERIO_OPEN_PICKER=remotes also opens its "Remote computers" submenu.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, point, px, size};
use halterio_ui::*;

fn main() {
    tracing_subscriber::fmt().with_env_filter("warn").init();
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
        appearance::init(appearance::AppearanceMode::Dark, settings.theme_selection,
            settings.accent, settings.surface, cx);
        history::init(settings.git_history_columns, settings.git_history_column_widths,
            settings.git_history_column_order, settings.git_history_author_display, cx);
        composer::init(cx, settings.composer_send_behavior);
        terminal::panel::init(cx);
        app_menus::init(cx);
        let state = cx.new(|_| {
            let mut s = state::AppState::new();
            s.connection = halterio_proto::view::ConnectionStatus::Ready;
            s.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
            s.local_device_id = Some("local".into());
            s.devices = serde_json::from_value(serde_json::json!([
                {"id":"local","name":"Studio Mac","platform":"macos","lastSeenAt":null},
                {"id":"remote","name":"Build server","platform":"linux","lastSeenAt":null},
                {"id":"long","name":"Design team's very long workstation name","platform":"linux","lastSeenAt":null}
            ])).unwrap();
            s.auto_selected = true;
            s.chats_synced = true;
            s.spaces_synced = true;
            s.spaces = serde_json::from_value(serde_json::json!([
                {"id":"a","deviceId":"local","path":"/projects/anara","repositoryId":"github.com/anara/anara","createdAt":"2026-09-15T00:00:00Z"},
                {"id":"b","deviceId":"remote","path":"/projects/anara","repositoryId":"github.com/anara/anara","createdAt":"2026-09-15T00:00:00Z"},
                {"id":"c","deviceId":"long","path":"/projects/design-system-with-a-long-project-name","createdAt":"2026-09-15T00:00:00Z"},
                {"id":"d","deviceId":"unknown","path":"/projects/fieldnotes","createdAt":"2026-09-15T00:00:00Z"}
            ])).unwrap();
            if let Ok(space) = std::env::var("HALTERIO_FIXTURE_PROJECT") {
                s.selected_space = Some(space);
            }
            if let Some(computers) = std::env::var("HALTERIO_FIXTURE_CLOUD")
                .ok()
                .and_then(|n| n.parse::<usize>().ok())
            {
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
                s.spaces[0].github_repo = Some("anara/anara".into());
                s.cloud_repos = Some(vec![halterio_proto::GithubRepo {
                    full_name: "anara/anara".into(),
                    clone_url: "https://github.com/anara/anara.git".into(),
                    default_branch: "main".into(),
                    private: true,
                    description: None,
                    pushed_at: 0,
                }]);
                s.set_cloud_computers(&halterio_proto::CloudComputers {
                    computers: (1..=computers)
                        .map(|n| halterio_proto::CloudComputer {
                            id: format!("cc-{n}"),
                            name: if n == 1 {
                                "Cloud computer".into()
                            } else {
                                format!("Cloud computer {n}")
                            },
                            state: "stopped".into(),
                            device_id: Some(format!("dev-cc-{n}")),
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                });
                s.workspace_scope = Some(halterio_proto::WorkspaceScope::Synced);
                s.selected_space = Some("a".into());
            }
            s
        });
        let boot = EngineBootConfig { data_dir: data, ipc_port: 0, edge_url: String::new(),
            edge_token: None, org_id: None, workos_client_id: None,
            default_harness: HarnessId::ClaudeCode };
        let panels = std::env::var_os("HALTERIO_FIXTURE_CANVAS_PANELS").is_some();
        let wide = panels || std::env::var_os("HALTERIO_FIXTURE_SESSION_CARD").is_some();
        let width = if wide { 1400. } else { 1000. };
        let window = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(width), px(680.))))),
            ..Default::default()
        }, |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))).unwrap();
        state.update(cx, |_, cx| cx.notify());
        // HALTERIO_FIXTURE_CANVAS_PANELS opens the canvas's side pane and,
        // with a project, its explorer.
        if panels {
            cx.spawn(async move |cx| {
                // After the first frame, once the shell's handlers are mounted.
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                window.update(cx, |_, window, cx| {
                    window.dispatch_action(Box::new(shell::ToggleChanges), cx);
                    window.dispatch_action(Box::new(shell::ToggleFiles), cx);
                }).ok();
            }).detach();
        }
        cx.activate(true);
    });
}
