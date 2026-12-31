//! The retry row at the foot of the transcript when a turn failed on a
//! provider error (IM20, turn reliability). `--state` picks what it says:
//! `waiting` (default: retry 2 of 3 in 30 s), `first` (retry 1 of 3, a
//! dropped connection), `retrying`, `gave-up`, `no-start` (a retry that
//! couldn't start), or `queued`, which waits with a message queued behind it.
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>` saves
//! `retry-<state>.png` there and quits. No engine runs and nothing is sent.
//!
//! `cargo run -p halterio-ui --example turn-retry-fixture --features turn-retry-fixture`
use chrono::{TimeDelta, Utc};
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_proto::turn_retry::{TransientCause, TurnRetry, TurnRetryState};
use halterio_proto::{DoneStatus, NativeTurnOutcome, Session, SessionStatus};
use halterio_ui::*;

const CHAT: &str = "fixture-chat";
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

fn wait(name: &str) -> TurnRetry {
    // A little past the whole second, so the countdown reads 30 s at first.
    let due = Utc::now() + TimeDelta::milliseconds(29_600);
    let (state, attempt, due_at, cause) = match name {
        "first" => (
            TurnRetryState::Waiting,
            1,
            Some(Utc::now() + TimeDelta::milliseconds(9_600)),
            TransientCause::Connection,
        ),
        "retrying" => (
            TurnRetryState::Retrying,
            3,
            None,
            TransientCause::ServerError,
        ),
        "gave-up" => (TurnRetryState::GaveUp, 3, None, TransientCause::Overloaded),
        "no-start" => (TurnRetryState::GaveUp, 1, None, TransientCause::ServerError),
        _ => (
            TurnRetryState::Waiting,
            2,
            Some(due),
            TransientCause::Overloaded,
        ),
    };
    TurnRetry {
        state,
        attempt,
        due_at,
        cause,
    }
}

fn chat() -> halterio_proto::Chat {
    serde_json::from_value(serde_json::json!({
        "id": CHAT, "deviceId": DEVICE, "title": "Fix the build", "archived": false,
        "createdAt": Utc::now() - TimeDelta::hours(1),
    }))
    .unwrap()
}

fn session(retry: TurnRetry) -> Session {
    let now = Utc::now();
    Session {
        last_turn_outcome: Some(NativeTurnOutcome {
            status: DoneStatus::Errored,
            finished_at: now,
            limit: None,
            retry: Some(retry),
        }),
        terminal_activity: None,
        last_completed_turn: None,
        chat_id: CHAT.into(),
        device_id: DEVICE.into(),
        status: SessionStatus::Errored,
        started_at: None,
        updated_at: now,
        running_subagents: 0,
        open_dialogs: Vec::new(),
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
    let name = argument("--state").unwrap_or_else(|| "waiting".into());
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
                state.local_device_id = Some(DEVICE.into());
                state.chats = vec![chat()];
                state.selected_chat = Some(CHAT.into());
                state.sessions = vec![session(wait(&name))];
                if name == "queued" {
                    state.queue = vec![
                        serde_json::from_value(serde_json::json!({
                            "id": "q-1", "text": "Then update the changelog",
                            "issuedBy": DEVICE, "issuedAt": 1,
                        }))
                        .unwrap(),
                    ];
                }
                state
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(820.), px(420.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let composer = cx.new(|cx| composer::Composer::new(state, cx));
                        cx.new(|_| Fixture { composer })
                    },
                )
                .expect("open the turn retry fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let file = dir.join(format!("retry-{name}.png"));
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
