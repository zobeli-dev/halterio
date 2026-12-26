//! Settings → Notifications, isolated, with every switch on. The app-icon
//! section (Dock, Taskbar or Launcher) shows only where the platform draws
//! the Needs you count: on Linux, a desktop whose launcher draws it, with
//! `halterio.desktop` installed (try `XDG_CURRENT_DESKTOP=KDE` and
//! `XDG_DATA_HOME` holding `applications/halterio.desktop`, on a D-Bus
//! session). `HALTERIO_PALETTE_LIGHT` shows the light appearance. No engine
//! runs.
//!
//! "When a notification fires" (IM38) shows as the engine would answer:
//! `HALTERIO_FIXTURE_HOOK=off` (the default), `set` (a command and a URL,
//! with a passed test), `failed` (a failed test) or `edited` (an unsaved
//! change).
//!
//! `--capture <dir>` saves `notifications.png` there and quits (works with the
//! screen locked).
//!
//! `cargo run -p halterio-ui --example notifications-settings-fixture --features notifications-settings-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::*;

struct Fixture {
    page: Entity<settings::notifications::NotificationsPage>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(self.page.clone())
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let capture = {
        let mut args = std::env::args();
        args.find(|arg| arg == "--capture")
            .and_then(|_| args.next())
            .map(std::path::PathBuf::from)
    };
    // As the app does on its first state change: this starts the check for a
    // launcher that draws the count. Give it a moment before the first frame.
    // Linux only: on macOS it would create the NSApplication before gpui does.
    #[cfg(target_os = "linux")]
    {
        notify::set_badge(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !notify::badge_supported() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    eprintln!("badge supported: {}", notify::badge_supported());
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
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(900.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let page = cx.new(|cx| {
                            let mut page = settings::notifications::NotificationsPage::new(
                                true, true, true, true, true, true, true, true, true, true, cx,
                            );
                            page.set_hook_card(hook_card(cx));
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the Notifications fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        match w.render_to_image() {
                            Ok(image) => {
                                if let Err(err) = image.save(dir.join("notifications.png")) {
                                    eprintln!("couldn't save the capture: {err}");
                                }
                            }
                            Err(err) => eprintln!("couldn't capture the window: {err}"),
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}

/// The notification hook card in the scene `HALTERIO_FIXTURE_HOOK` names.
fn hook_card<T>(cx: &mut Context<T>) -> Entity<settings::notify_hook::NotifyHookCard> {
    use halterio_engine::notify_hook::{NotifyHookSettings, NotifyHookStatus, Outcome, TestReply};
    let scene = std::env::var("HALTERIO_FIXTURE_HOOK").unwrap_or_else(|_| "off".into());
    let state = cx.new(|_| state::AppState::new());
    cx.new(|cx| {
        let mut card = settings::notify_hook::NotifyHookCard::new(state, cx);
        let settings = if scene == "off" {
            NotifyHookSettings::default()
        } else {
            NotifyHookSettings {
                command: "~/bin/on-notification --quiet".into(),
                url: "https://ntfy.sh/my-halterio".into(),
            }
        };
        card.show_status(
            NotifyHookStatus {
                settings,
                supported: true,
            },
            cx,
        );
        let ok = |code| Outcome {
            ok: true,
            code: Some(code),
            ..Default::default()
        };
        match scene.as_str() {
            "set" => card.show_test(
                TestReply {
                    command: Some(ok(0)),
                    url: Some(ok(200)),
                },
                cx,
            ),
            "failed" => card.show_test(
                TestReply {
                    command: Some(Outcome {
                        error: Some(
                            "Couldn’t start /home/me/bin/on-notification: No such file or directory (os error 2)"
                                .into(),
                        ),
                        ..Default::default()
                    }),
                    url: Some(ok(200)),
                },
                cx,
            ),
            "edited" => card.fixture_type_command("osascript -e 'display notification \"Halterio\"'", cx),
            _ => {}
        }
        card
    })
}
