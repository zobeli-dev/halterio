//! Local's work beside the synced workspace, and what a start left waiting
//! (`crates/ui/src/shell/local_work.rs`), over a real engine and Shell with
//! a temp profile. Nothing runs, nothing is sent, nobody is signed in.
//!
//! `HALTERIO_LOCAL_WORK_VIEW` picks what is on screen:
//! - `card` (default): the synced workspace, with work only Local has.
//! - `import`: “Import from Local”, one session unticked.
//! - `copy`, `asked`, `local`: a start that left its work waiting, and why.
//! - `resumed`: the sessions an ordinary start picked back up.
//! - `pending`: the account menu while sync waits for the next start.
//! - `staying`: the account menu in Local by choice.
//! - `settings`: Settings → General → Unfinished work (`HALTERIO_LOCAL_WORK_HELD`
//!   shows it after such a start).
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `local-work-<view>.png` there and quits (macOS).
//!
//! `cargo run -p halterio-ui --example local-work-fixture --features ui-fixture`
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_engine::boot_hold::{BootSession, BootStatus, HoldReason};
use halterio_engine::local_import::{LocalImportStatus, LocalSession};
use halterio_proto::WorkspaceScope;
use halterio_ui::*;
use serde_json::json;

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn local() -> LocalImportStatus {
    let now = chrono::Utc::now().timestamp_millis();
    let session =
        |id: &str, title: &str, project: &str, hours: i64, hive, side_chats| LocalSession {
            chat_id: id.into(),
            title: Some(title.into()),
            project: Some(project.into()),
            last_active_ms: now - hours * 3_600_000,
            hive,
            side_chats,
        };
    let sessions = vec![
        session("l1", "Fix the flaky login test", "acme-api", 2, false, 0),
        session("l2", "Release watcher", "acme-api", 5, true, 3),
        session("l3", "Port the billing webhooks", "acme-api", 27, false, 1),
        session(
            "l4",
            "Why does the build take 9 minutes?",
            "acme-web",
            50,
            false,
            0,
        ),
    ];
    LocalImportStatus {
        available_chats: 8,
        available_spaces: 1,
        imported_before: true,
        sessions,
        continued_chats: 1,
        newest_ms: now,
        dismissed: false,
    }
}

fn status(view: &str) -> BootStatus {
    let session = |id: &str, title: &str| BootSession {
        chat_id: id.into(),
        title: Some(title.into()),
    };
    let sessions = vec![
        session("one", "Fix the flaky login test"),
        session("two", "Port the billing webhooks to the new queue"),
    ];
    let held = match view {
        "copy" => HoldReason::Copy,
        "settings" if std::env::var_os("HALTERIO_LOCAL_WORK_HELD").is_some() => HoldReason::Copy,
        "asked" => HoldReason::Asked,
        "local" => HoldReason::Local,
        "resumed" => {
            return BootStatus {
                resumed: sessions,
                ..BootStatus::default()
            };
        }
        _ => return BootStatus::default(),
    };
    BootStatus {
        held: Some(held),
        interrupted: sessions,
        ..BootStatus::default()
    }
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let view = std::env::var("HALTERIO_LOCAL_WORK_VIEW").unwrap_or_else(|_| "card".into());
    let temp = tempfile::tempdir()?;
    let runtime = tokio::runtime::Runtime::new()?;
    let core = runtime.block_on(async {
        halterio_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(halterio_engine::default_registry()),
            halterio_proto::HarnessId::ClaudeCode,
            None,
        )
    })?;
    for (id, title) in [
        ("one", "Fix the flaky login test"),
        ("two", "Port the billing webhooks to the new queue"),
        ("three", "Add rate limiting to the public API"),
    ] {
        core.workspace
            .create_chat(id, None, Some(&core.device_id), None, None)?;
        core.workspace.rename_chat(id, title)?;
    }
    let ipc_port = port();
    let data = temp.path().join("ui");
    std::fs::create_dir(&data)?;
    let _ipc = runtime.block_on(halterio_engine::serve_ipc(
        ipc_port,
        &data,
        core.rpc_service(),
    ))?;
    let boot = EngineBootConfig {
        data_dir: data.clone(),
        ipc_port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: halterio_proto::HarnessId::ClaudeCode,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
    let chats = core.workspace.read_chats()?;
    let device = core.device_id.clone();
    let scope = match view.as_str() {
        "pending" | "staying" | "local" => WorkspaceScope::Local,
        _ => WorkspaceScope::Synced,
    };
    if matches!(view.as_str(), "staying" | "local") {
        halterio_engine::workspace_choice::open_local(&data)?;
    }
    if view == "settings" {
        // SAFETY: before any thread of the app starts.
        unsafe { std::env::set_var("HALTERIO_OPEN_ROUTE", "settings/general") };
    }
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
            history::init(
                settings.git_history_columns,
                settings.git_history_column_widths,
                settings.git_history_column_order,
                settings.git_history_author_display,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            terminal::panel::init(cx);
            app_menus::init(cx);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.fixture_attachment_engine(handle);
                s.connection = halterio_proto::view::ConnectionStatus::Ready;
                s.workspace_scope = Some(scope);
                s.auth = Some(
                    serde_json::from_value(json!({
                        "state": "signedIn",
                        "user": {"id": "user-1", "email": "ada@example.com", "name": "Ada"},
                        "orgId": "org-1",
                    }))
                    .unwrap(),
                );
                s.local_device_id = Some(device.clone());
                s.devices = vec![
                    serde_json::from_value(json!({"id": device, "name": "This device",
                    "platform": std::env::consts::OS, "lastSeenAt": null}))
                    .unwrap(),
                ];
                s.chats = chats;
                s.selected_chat = Some("three".into());
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s.no_project = true;
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(1000.), px(760.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            state.update(cx, |_, cx| cx.notify());
            cx.activate(true);
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(800))
                    .await;
                let _ = window.update(cx, |shell, window, cx| {
                    let local = if matches!(view.as_str(), "card" | "import") {
                        local()
                    } else {
                        LocalImportStatus::default()
                    };
                    shell.fixture_local_work(status(&view), local, cx);
                    match view.as_str() {
                        "import" => shell.fixture_local_import(&["l4"], cx),
                        "pending" => shell.fixture_account_menu(false, cx),
                        "staying" => shell.fixture_account_menu(true, cx),
                        "settings" => shell.fixture_settings_search("restart without", window, cx),
                        _ => {}
                    }
                });
                if view == "settings" {
                    cx.background_executor()
                        .timer(Duration::from_millis(400))
                        .await;
                    let _ =
                        window.update(cx, |shell, _, cx| shell.fixture_open_settings_result(cx));
                }
                if let Some(dir) = capture {
                    cx.background_executor()
                        .timer(Duration::from_millis(1200))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let file = dir.join(format!("local-work-{view}.png"));
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(&file).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
