//! Session composer footer after the pull-request count chip was removed.
//! The session is linked to pull request 49; that count stays off this row.
//! Checkout, branch, and the usage/context rings remain.
//!
//!   cargo run -p halterio-ui --example composer-footer-fixture \
//!     --features composer-footer-fixture -- --capture <output-dir>
//!
//! `HALTERIO_FOOTER_DEBUG` arms debug mode for the next message: the bug
//! button beside the attachment one lit, a "Debug" chip above the text.
//!
//! `HALTERIO_FOOTER_DICTATING` starts dictation with a fake transcriber: the
//! voice track up across the action row, as while holding the microphone
//! (DAN-115). The capture is then named `composer-footer-dictating.png`.
//!
//! `--capture` saves `composer-footer.png` through `render_to_image` and quits.
//! That call is macOS-only; off macOS the flag exits with an error instead of
//! writing nothing. Nothing is sent.
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::*;

const CHAT: &str = "footer-chat";
const DEVICE: &str = "dev-laptop";

struct Fixture {
    composer: Entity<composer::Composer>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .flex()
            .flex_col()
            .justify_end()
            .child(self.composer.clone())
    }
}

fn session_state() -> state::AppState {
    let mut app = state::AppState::new();
    app.local_device_id = Some(DEVICE.into());
    app.spaces = vec![
        serde_json::from_value(serde_json::json!({
            "id": "app",
            "deviceId": DEVICE,
            "path": "/repo/halterio",
            "name": "halterio",
            "gitDetected": true,
            "createdAt": "2026-10-30T00:00:00Z",
        }))
        .unwrap(),
    ];
    app.selected_space = Some("app".into());
    app.chats = vec![
        serde_json::from_value(serde_json::json!({
            "id": CHAT,
            "deviceId": DEVICE,
            "title": "Composer footer",
            "archived": false,
            "cwd": "/repo/halterio",
            "branch": "feat/composer-footer",
            "checkoutId": null,
            "spaceId": "app",
            "createdAt": "2026-10-30T00:00:00Z",
            "lastMessagePreview": null,
            "lastMessageAt": null,
            "config": {
                "harness": "codex",
                "model": null,
                "reasoning": null,
                "sandbox": "workspace-write"
            }
        }))
        .unwrap(),
    ];
    app.selected_chat = Some(CHAT.into());
    app.context_usage = Some(halterio_proto::ContextUsage {
        tokens: Some(84_000),
        window: Some(200_000),
    });
    // Present on purpose: the old footer chip would have painted "49" here.
    app.sidebar_preferences.pull_requests = vec![
        serde_json::from_value(serde_json::json!({
            "sessionId": CHAT,
            "url": "https://github.com/acme/app/pull/49",
            "source": "created",
            "linkedAtMs": 49,
            "summary": {
                "provider": "github",
                "number": 49,
                "title": "Remove the footer chip",
                "url": "https://github.com/acme/app/pull/49",
                "state": "open",
                "baseRef": "main",
                "headRef": "feat/composer-footer"
            }
        }))
        .unwrap(),
    ];
    app
}

fn usage_snapshot() -> halterio_proto::AgentAccountsSnapshot {
    serde_json::from_value(serde_json::json!({
        "accounts": [{
            "id": "codex-active",
            "harness": "codex",
            "email": null,
            "planLabel": null,
            "active": true,
            "switchable": true,
            "usageWindows": [{ "label": "5h", "usedFraction": 0.18, "resetsAt": null }]
        }],
        "warnings": []
    }))
    .unwrap()
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let capture = argument("--capture").map(std::path::PathBuf::from);
    if capture.is_some() && !cfg!(target_os = "macos") {
        anyhow::bail!(
            "--capture saves composer-footer.png with render_to_image, which is implemented \
             on macOS only. Off macOS, run the fixture without --capture."
        );
    }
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
            app_menus::init(cx);
            agent_usage::seed(usage_snapshot(), cx);
            let state = cx.new(|_| session_state());
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(880.), px(360.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let composer = cx.new(|cx| {
                            let mut composer = composer::Composer::new(state, cx);
                            if std::env::var_os("HALTERIO_FOOTER_DEBUG").is_some() {
                                composer.set_debug_mode(true, cx);
                            }
                            if std::env::var_os("HALTERIO_FOOTER_DICTATING").is_some() {
                                composer.fixture_dictating(cx);
                            }
                            composer
                        });
                        cx.new(|_| Fixture { composer })
                    },
                )
                .expect("open the composer footer fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let file = dir.join(if std::env::var_os("HALTERIO_FOOTER_DICTATING").is_some() {
                    "composer-footer-dictating.png"
                } else {
                    "composer-footer.png"
                });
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
                                if let Err(error) = image.save(&file) {
                                    eprintln!(
                                        "composer-footer-fixture: could not save {}: {error}",
                                        file.display()
                                    );
                                }
                            }
                            Err(error) => {
                                eprintln!(
                                    "composer-footer-fixture: render_to_image failed: {error:#}"
                                );
                            }
                        }
                        // Drop the composer (and its ComposerInput focus handle)
                        // before quit. A debug build panics if that handle leaks.
                        w.remove_window();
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
