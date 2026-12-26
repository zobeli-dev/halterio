//! Settings → Connectors, isolated (IM9): MCP servers every new session on
//! this computer gets. `--scene` picks what is shown: `list` (default: one
//! ready, one waiting for its token, one custom server off in a project),
//! `edit` (the custom server's form open), `new` (a new Slack connector's
//! form) or `empty`. `HALTERIO_PALETTE_LIGHT` shows the light appearance;
//! `--capture <dir>` saves `connectors-<scene>.png` there and quits. No
//! engine runs.
//!
//! `cargo run -p halterio-ui --example connectors-fixture --features connectors-fixture`
use std::collections::BTreeMap;

use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_proto::automations::{AutomationTool, tool_from_preset};
use halterio_proto::connectors::{Connector, ConnectorsSnapshot};
use halterio_ui::*;

struct Fixture {
    page: Entity<settings::connectors::ConnectorsPage>,
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(self.page.clone())
    }
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

fn preset(id: &str, ready: bool) -> Connector {
    let mut tool = tool_from_preset(id).expect("a preset");
    tool.ready = ready;
    Connector {
        tool,
        enabled: true,
        off_projects: Vec::new(),
    }
}

fn snapshot(scene: &str) -> ConnectorsSnapshot {
    if scene == "empty" {
        return ConnectorsSnapshot::default();
    }
    let github = Connector {
        tool: AutomationTool {
            kind: "custom".into(),
            name: "github".into(),
            command: "npx".into(),
            args: vec!["-y".into(), "@modelcontextprotocol/server-github".into()],
            env: BTreeMap::from([("GITHUB_PERSONAL_ACCESS_TOKEN".to_string(), String::new())]),
            ready: true,
        },
        enabled: true,
        off_projects: vec!["website".into()],
    };
    let mut connectors = vec![preset("slack", true), preset("sentry", false), github];
    if scene == "new" {
        connectors.remove(0);
    }
    ConnectorsSnapshot { connectors }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let scene = argument("--scene").unwrap_or_else(|| "list".into());
    let capture = argument("--capture").map(std::path::PathBuf::from);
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
                let mut s = state::AppState::new();
                s.local_device_id = Some("local".into());
                s.spaces_synced = true;
                let space = |id: &str, device: &str| {
                    serde_json::from_value(serde_json::json!({
                        "id": id,
                        "deviceId": device,
                        "path": format!("/Users/dana/GitSources/{id}"),
                        "createdAt": "2026-09-08T00:00:00Z",
                    }))
                    .unwrap()
                };
                // The Studio's project isn't this computer's: not listed.
                s.spaces = vec![
                    space("backend", "local"),
                    space("website", "local"),
                    space("fieldnotes", "local"),
                    space("render-farm", "studio"),
                ];
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(860.), px(840.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let scene = scene.clone();
                        let page = cx.new(|cx| {
                            let mut page = settings::connectors::ConnectorsPage::new(state, cx);
                            page.show_snapshot(snapshot(&scene), cx);
                            match scene.as_str() {
                                "edit" => page.fixture_open(Some("github"), "custom", cx),
                                "new" => page.fixture_open(None, "slack", cx),
                                _ => {}
                            }
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the connectors fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let file = dir.join(format!("connectors-{scene}.png"));
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(&file).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            } else {
                cx.on_window_closed(|cx, _| cx.quit()).detach();
            }
        });
    Ok(())
}
