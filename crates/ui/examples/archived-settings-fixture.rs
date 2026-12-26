//! Settings → Settled sessions, isolated: four settled sessions on two
//! devices, so the rows, their Reopen buttons and Delete all show.
//! `HALTERIO_ARCHIVED_EMPTY` shows the empty page; `HALTERIO_PALETTE_LIGHT`
//! the light appearance; `--capture <dir>` saves `archived.png`
//! (`archived-empty.png`) there and quits. No engine runs.
//!
//! `cargo run -p halterio-ui --example archived-settings-fixture --features archived-settings-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_ui::*;

fn device(id: &str, name: &str) -> halterio_proto::Device {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "name": name,
        "platform": "macos",
        "version": "0.5.0",
        "lastSeenAt": chrono::Utc::now(),
    }))
    .unwrap()
}

fn chat(id: &str, device: &str, title: &str, cwd: &str, hours_ago: i64) -> halterio_proto::Chat {
    let at = chrono::Utc::now() - chrono::TimeDelta::hours(hours_ago);
    serde_json::from_value(serde_json::json!({
        "id": id,
        "deviceId": device,
        "title": title,
        "archived": true,
        "cwd": cwd,
        "branch": null,
        "checkoutId": null,
        "config": null,
        "lastMessagePreview": null,
        "lastMessageAt": at,
        "createdAt": at,
    }))
    .unwrap()
}

/// The page over the app's background, as Settings shows it.
struct Fixture {
    page: Entity<settings::archived::ArchivedPage>,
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
    let empty = std::env::var_os("HALTERIO_ARCHIVED_EMPTY").is_some();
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
                let mut s = state::AppState::new();
                s.local_device_id = Some("dev-laptop".into());
                s.devices = vec![
                    device("dev-laptop", "MacBook Pro"),
                    device("dev-studio", "Studio"),
                ];
                if !empty {
                    s.chats = vec![
                        chat("c1", "dev-laptop", "Fix the flaky sync test", "/Users/me/halterio", 3),
                        chat("c2", "dev-studio", "Draft the 0.5.0 release notes", "/Users/me/site", 26),
                        chat("c3", "dev-laptop", "Try a lighter sidebar", "/Users/me/halterio", 50),
                        chat("c4", "dev-studio", "Profile cold start", "/Users/me/halterio", 120),
                    ];
                }
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(700.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let page = cx.new(|cx| settings::archived::ArchivedPage::new(state, cx));
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the Settled sessions fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let name = if empty { "archived-empty" } else { "archived" };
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
