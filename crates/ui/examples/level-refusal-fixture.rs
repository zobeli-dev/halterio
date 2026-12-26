//! DAN-118: a side chat a lead started at Read only on an agent that can't
//! hold it here. By default the run was refused, and its card offers "Run
//! with Full access"; `--fallback` shows the reply when Settings asked for
//! Full access instead, which opens with a notice, and `--parent` the one a
//! lead with Full access started (DAN-120). `HALTERIO_PALETTE_LIGHT` shows
//! the light appearance; `--capture <dir>` saves
//! `level-refusal[-fallback|-parent][-light].png` there and quits. No
//! engine runs and nothing is sent.
//!
//! `cargo run -p halterio-ui --example level-refusal-fixture --features level-refusal-fixture`
use chrono::{TimeDelta, Utc};
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use halterio_proto::run_errors::{FullAccessBy, level_fell_back, level_refused};
use halterio_ui::*;

const CHAT: &str = "fixture-chat";
const DEVICE: &str = "dev-laptop";
const CAUSE: &str = "Claude Code’s sandbox doesn’t run on Windows";

struct Fixture {
    transcript: Entity<transcript::Transcript>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(self.transcript.clone())
    }
}

fn entry(id: &str, role: MessageRole, parts: Vec<MessagePart>, at: i64) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts,
        created_at: at,
        device_id: DEVICE.into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

fn text(id: &str, text: &str) -> MessagePart {
    MessagePart::Text {
        id: id.into(),
        text: text.into(),
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let parent = std::env::args().any(|arg| arg == "--parent");
    let fallback = parent || std::env::args().any(|arg| arg == "--fallback");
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
            app_menus::init(cx);
            let now = Utc::now();
            let at = (now - TimeDelta::minutes(3)).timestamp_millis();
            let brief = "Inventory how customers can customize the portal: themes, pages, \
                         widgets, roles and tenant settings. Read only: change no files.";
            let by = if parent { FullAccessBy::Parent } else { FullAccessBy::Settings };
            let reply = if fallback {
                vec![
                    MessagePart::Error {
                        id: "e0".into(),
                        message: level_fell_back(CAUSE, "Read only", by),
                    },
                    text("t1", "I’ll start with the theme and branding settings."),
                ]
            } else {
                vec![MessagePart::Error {
                    id: "e0".into(),
                    message: level_refused(CAUSE, "Read only", &[]),
                }]
            };
            let entries = vec![
                entry("u1", MessageRole::User, vec![text("t0", brief)], at),
                entry("a1", MessageRole::Assistant, reply, at + 1_000),
            ];
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.local_device_id = Some(DEVICE.into());
                state.chats = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": CHAT, "deviceId": DEVICE, "title": "Portal customization inventory",
                        "archived": false, "createdAt": now - TimeDelta::minutes(5),
                    }))
                    .unwrap(),
                ];
                state
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(820.), px(520.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let transcript = cx.new(|cx| transcript::Transcript::new(state, cx));
                        transcript.update(cx, |t, cx| {
                            t.fixture_sandbox_conversation(CHAT, entries, cx)
                        });
                        cx.new(|_| Fixture { transcript })
                    },
                )
                .expect("open the level refusal fixture");
            cx.activate(true);
            let capturing = capture.is_some();
            cx.spawn(async move |cx| {
                let Some(dir) = capture else {
                    return;
                };
                // Rows are built off the UI thread.
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1500))
                    .await;
                let _ = std::fs::create_dir_all(&dir);
                let light = if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                    "-light"
                } else {
                    ""
                };
                let file = dir.join(format!(
                    "level-refusal{}{light}.png",
                    if parent { "-parent" } else if fallback { "-fallback" } else { "" }
                ));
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
            if !capturing {
                cx.on_window_closed(|cx, _| cx.quit()).detach();
            }
        });
    Ok(())
}
