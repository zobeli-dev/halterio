//! The session side pane's Computer surface, inside a real shell.
//! HALTERIO_COMPUTER_PANE picks the state: `app` (the default: the window an
//! agent is using), `working` (the same, mid-command), `empty` (nothing yet),
//! `no-capture` (Screen Recording missing) or `off`. HALTERIO_COMPUTER_PANE_PNG
//! shows that image instead of the built-in one. `--capture <dir>` saves
//! `<state>.png` there and quits. Nothing is captured or sent.
use base64::Engine as _;
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_engine::computer_use::{
    ComputerUseView, FrameKind, Permission, PermissionKind, ViewFrame,
};
use halterio_ui::*;

const CHAT: &str = "browser-fixture";
/// Any PNG, when none is given.
const FALLBACK: &[u8] = include_bytes!("../assets/file-icons/files/nuxt.png");

fn view(what: &str) -> anyhow::Result<ComputerUseView> {
    let png = match std::env::var_os("HALTERIO_COMPUTER_PANE_PNG") {
        Some(path) => std::fs::read(path)?,
        None => FALLBACK.to_vec(),
    };
    let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    let frame = ViewFrame {
        id: 7,
        kind: FrameKind::App,
        width: number(16),
        height: number(20),
        png: base64::engine::general_purpose::STANDARD.encode(&png),
    };
    let working = what == "working";
    let showing = matches!(what, "app" | "working");
    Ok(ComputerUseView {
        supported: true,
        enabled: what != "off",
        owner: (what != "off").then(|| CHAT.to_string()),
        busy: working,
        last_action: showing.then(|| "click in TextEdit".to_string()),
        last_note: showing.then(String::new),
        frame: showing.then_some(frame),
        app: showing.then(|| "TextEdit".to_string()),
        personal_data: false,
        clipboard_secrets: false,
        hidden_desktop: None,
        permissions: vec![Permission {
            kind: PermissionKind::ScreenRecording,
            granted: what != "no-capture",
        }],
    })
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let what = std::env::var("HALTERIO_COMPUTER_PANE").unwrap_or_else(|_| "app".into());
    let shown = view(&what)?;
    let capture = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        gpui_tokio::init(cx);
        halterio_editor::init(cx);
        let settings = settings::UiSettings::default();
        settings.save(&data).unwrap();
        settings::init(settings.clone(), data.clone(), cx);
        let fonts = typography::register_fonts(cx);
        typography::init(settings.ui_font_family.clone(), settings.ui_font_size, settings.terminal_font_family.clone(), settings.terminal_font_size, settings.code_font_family.clone(), settings.code_font_size, fonts, cx);
        theme_library::init(data.clone(), cx);
        appearance::init(if std::env::var_os("HALTERIO_COMPUTER_PANE_LIGHT").is_some() { appearance::AppearanceMode::Light } else { appearance::AppearanceMode::Dark }, settings.theme_selection, settings.accent, settings.surface, cx);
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
            s.devices = vec![serde_json::from_value(serde_json::json!({"id":"local","name":"This device","platform":std::env::consts::OS,"lastSeenAt":null})).unwrap()];
            s.selected_chat = Some("browser-fixture".into()); s.selected_space = Some("project".into());
            s.auto_selected = true; s.chats_synced = true; s.spaces_synced = true;
            s.spaces = vec![serde_json::from_value(serde_json::json!({"id":"project","deviceId":"local","path":"/tmp/fieldnotes","createdAt":"2026-09-08T00:00:00Z"})).unwrap()];
            s.chats = vec![serde_json::from_value(serde_json::json!({"id":"browser-fixture","deviceId":"local","spaceId":"project","title":"Build the Fieldnotes workspace","archived":false,"createdAt":"2026-09-08T00:00:00Z","config":{"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":null,"sandbox":"workspace-write"}})).unwrap()];
            s
        });
        let boot = EngineBootConfig { data_dir: data, ipc_port: 0, edge_url: String::new(), edge_token: None, org_id: None, workos_client_id: None, default_harness: HarnessId::ClaudeCode };
        let window = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(12.),px(30.)), size(px(1100.),px(800.))))),
            titlebar: Some(gpui::TitlebarOptions { title: None, appears_transparent: true, traffic_light_position: Some(gpui::point(px(14.),px(14.))) }),
            app_owns_titlebar_drag: true,
            ..Default::default()
        }, |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))).unwrap();
        state.update(cx, |_, cx| cx.notify());
        cx.spawn(async move |cx| {
            // After the first frame, once the shell has picked up the chat.
            cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
            window.update(cx, |shell, _, cx| shell.fixture_show_computer(shown, cx)).ok();
            if let Some(dir) = capture {
                cx.background_executor().timer(std::time::Duration::from_millis(1200)).await;
                let _ = std::fs::create_dir_all(&dir);
                let window: gpui::AnyWindowHandle = window.into();
                let _ = window.update(cx, |_, w, cx| {
                    w.draw(cx).clear();
                    if let Ok(image) = w.render_to_image() {
                        image.save(dir.join(format!("{what}.png"))).ok();
                    }
                });
                cx.update(|cx| cx.quit());
            }
        }).detach();
        cx.activate(true);
    });
    Ok(())
}
