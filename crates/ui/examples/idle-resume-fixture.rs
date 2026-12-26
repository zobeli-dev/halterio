//! IM1: the card that asks before a send resumes a large Claude session whose
//! prompt cache has expired (docs/IMPROVEMENTS.md, "IM1"). The session is a
//! Claude Code one with 182,400 tokens of context, idle for 3 hours.
//! `--state` picks the card: `ask` (default), `more` (its "⋯" menu open),
//! `compacting` (the draft queued while Claude compacts) or `summary` (the new
//! session being made).
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>` saves
//! `idle-resume-<state>.png` there and quits. No engine runs and nothing is
//! sent.
//!
//! `cargo run -p halterio-ui --example idle-resume-fixture --features idle-resume-fixture`
use chrono::{TimeDelta, Utc};
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use halterio_proto::workspace::capabilities;
use halterio_ui::*;

const CHAT: &str = "fixture-chat";
const DEVICE: &str = "dev-laptop";
const DRAFT: &str = "Now wire the retry into the upload path and add a test for it.";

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

fn chat() -> halterio_proto::Chat {
    serde_json::from_value(serde_json::json!({
        "id": CHAT, "deviceId": DEVICE, "title": "Upload retries", "archived": false,
        "createdAt": Utc::now() - TimeDelta::hours(6), "cwd": "/Users/me/src/app",
        "config": { "harness": "claude-code", "sandbox": "workspace-write" },
    }))
    .unwrap()
}

fn entry(id: &str, role: MessageRole, at: i64) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: "t".into(),
            text: id.into(),
        }],
        created_at: at,
        device_id: DEVICE.into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: (role == MessageRole::Assistant).then_some(90_000),
    }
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
    let name = argument("--state").unwrap_or_else(|| "ask".into());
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
            history::init(
                settings.git_history_columns,
                settings.git_history_column_widths,
                settings.git_history_column_order,
                settings.git_history_author_display,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            app_menus::init(cx);
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                let idle_since = (Utc::now() - TimeDelta::hours(3)).timestamp_millis();
                state.local_device_id = Some(DEVICE.into());
                state.devices = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": DEVICE, "name": "Laptop", "platform": "macos",
                        "capabilities": [capabilities::FORK_FROM_SUMMARY_V1],
                    }))
                    .unwrap(),
                ];
                state.chats = vec![chat()];
                state.selected_chat = Some(CHAT.into());
                state.transcript = vec![
                    entry("u1", MessageRole::User, idle_since - 100_000),
                    entry("a1", MessageRole::Assistant, idle_since - 90_000),
                ];
                state.context_usage = Some(halterio_proto::ContextUsage {
                    tokens: Some(182_400),
                    window: Some(200_000),
                });
                state
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(820.), px(460.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let composer = cx.new(|cx| composer::Composer::new(state, cx));
                        let step = name.clone();
                        composer.update(cx, |composer, cx| {
                            composer.fixture_idle_resume(DRAFT, &step, cx)
                        });
                        cx.new(|_| Fixture { composer })
                    },
                )
                .expect("open the idle resume fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let file = dir.join(format!("idle-resume-{name}.png"));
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
