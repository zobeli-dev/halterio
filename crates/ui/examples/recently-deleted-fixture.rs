//! Settings → Recently deleted, isolated: four deleted sessions on two
//! devices and a Cloud machine, deleted from minutes to four weeks ago, so the
//! rows, their removal days, Restore, Delete now and Empty show.
//! `HALTERIO_TRASH_EMPTY` shows the empty page; `HALTERIO_TRASH_CONFIRM=empty|one`
//! opens Empty's or the first row's Delete now confirmation;
//! `HALTERIO_PALETTE_LIGHT` the light appearance; `--capture <dir>` saves
//! `recently-deleted.png` there and quits. No engine runs.
//!
//! `cargo run -p halterio-ui --example recently-deleted-fixture --features archived-settings-fixture`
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

fn space(id: &str, device: &str, path: &str) -> halterio_proto::Space {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "deviceId": device,
        "path": path,
        "createdAt": chrono::Utc::now(),
    }))
    .unwrap()
}

fn trashed(
    id: &str,
    device: &str,
    title: &str,
    space: Option<&str>,
    hours_ago: i64,
) -> halterio_proto::session_trash::TrashedSession {
    halterio_proto::session_trash::TrashedSession {
        session_id: id.into(),
        title: Some(title.into()),
        space_id: space.map(str::to_owned),
        device_id: device.into(),
        deleted_at_ms: (chrono::Utc::now() - chrono::TimeDelta::hours(hours_ago))
            .timestamp_millis(),
        deleted_by: "dev-laptop".into(),
        with_session_id: None,
    }
}

/// The page over the app's background, as Settings shows it.
struct Fixture {
    page: Entity<settings::recently_deleted::RecentlyDeletedPage>,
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
    let empty = std::env::var_os("HALTERIO_TRASH_EMPTY").is_some();
    let confirm = std::env::var("HALTERIO_TRASH_CONFIRM").ok();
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
                s.spaces = vec![
                    space("halterio", "dev-laptop", "/Users/me/halterio"),
                    space("site", "dev-studio", "/Users/me/site"),
                ];
                if !empty {
                    s.sidebar_preferences.trash = vec![
                        trashed(
                            "c1",
                            "dev-laptop",
                            "Fix the flaky sync test",
                            Some("halterio"),
                            0,
                        ),
                        trashed(
                            "c2",
                            "dev-studio",
                            "Draft the 0.5.0 release notes",
                            Some("site"),
                            26,
                        ),
                        trashed(
                            "c3",
                            "cloud-7f3a",
                            "Try a lighter sidebar on Cloud",
                            None,
                            24 * 12,
                        ),
                        trashed(
                            "c4",
                            "dev-laptop",
                            "Profile cold start",
                            Some("halterio"),
                            24 * 29 + 2,
                        ),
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
                        let page = cx.new(|cx| {
                            let mut page =
                                settings::recently_deleted::RecentlyDeletedPage::new(state, cx);
                            match confirm.as_deref() {
                                Some("empty") => page.fixture_confirm(None, cx),
                                Some(_) => page.fixture_confirm(Some("c1".into()), cx),
                                None => {}
                            }
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the Recently deleted fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let name = "recently-deleted";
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
