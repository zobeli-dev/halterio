//! Send later (IM14, docs/design/send-later.md): the send menu beside the
//! composer's send button and scheduled messages in the session's queue.
//!
//! `--view` picks what shows:
//! - `root` (default): the send menu, while a turn runs (Queue, Save as
//!   draft, Send later with the remembered choice).
//! - `later`: its Send later page, the choices with when each sends.
//! - `pick`: "Pick a time…".
//! - `queue`: the queue with an ordinary message and two scheduled ones.
//! - `row`: a scheduled message's time choices, opened from its queue row.
//! - `cloud`: the Send later page for a session on a Cloud computer.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `send-later-<view>.png` there and quits (macOS). No engine runs and
//! nothing is sent.
//!
//! `cargo run -p halterio-ui --example send-later-fixture --features send-later-fixture`
use chrono::{TimeDelta, Utc};
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_proto::{DoneStatus, NativeTurnOutcome, Session, SessionStatus};
use halterio_ui::*;

const CHAT: &str = "fixture-chat";
const DEVICE: &str = "dev-laptop";
const CLOUD: &str = "cloud-fixture-computer";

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

fn device(id: &str, name: &str, platform: &str) -> halterio_proto::Device {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": name, "platform": platform, "lastSeenAt": null,
        "capabilities": halterio_proto::capabilities::current(),
    }))
    .unwrap()
}

fn chat(device: &str) -> halterio_proto::Chat {
    serde_json::from_value(serde_json::json!({
        "id": CHAT, "deviceId": device, "title": "Fix the build", "archived": false,
        "createdAt": Utc::now() - TimeDelta::hours(1),
    }))
    .unwrap()
}

fn session(device: &str) -> Session {
    let now = Utc::now();
    Session {
        last_turn_outcome: Some(NativeTurnOutcome {
            status: DoneStatus::Completed,
            finished_at: now - TimeDelta::minutes(4),
            limit: None,
        }),
        terminal_activity: None,
        last_completed_turn: None,
        chat_id: CHAT.into(),
        device_id: device.into(),
        status: SessionStatus::Working,
        started_at: Some(now - TimeDelta::seconds(40)),
        updated_at: now,
        running_subagents: 0,
        open_dialogs: Vec::new(),
    }
}

fn row(id: &str, text: &str, send_at: Option<i64>) -> halterio_doc::QueuedMessage {
    let mut row = halterio_doc::QueuedMessage::new(id, text, DEVICE);
    row.issued_at = Utc::now().timestamp_millis();
    row.hold_for_turn_end = true;
    row.send_at = send_at;
    row
}

fn tomorrow_morning() -> i64 {
    let now = chrono::Local::now();
    let day = now.date_naive().succ_opt().unwrap();
    day.and_hms_opt(9, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Local)
        .earliest()
        .unwrap()
        .timestamp_millis()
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
    let view = argument("--view").unwrap_or_else(|| "root".into());
    let capture = argument("--capture").map(std::path::PathBuf::from);
    // The choice remembered from the last time: "In 10 minutes".
    std::fs::write(
        data.join("send-later-choice.json"),
        br#"{"choice":"in10Minutes"}"#,
    )?;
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
            let host = if view == "cloud" { CLOUD } else { DEVICE };
            let now = Utc::now().timestamp_millis();
            let queue_view = matches!(view.as_str(), "queue" | "row");
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.local_device_id = Some(DEVICE.into());
                state.devices = vec![
                    device(DEVICE, "MacBook Pro", "macos"),
                    device(CLOUD, "Cloud computer", "cloud"),
                ];
                state.chats = vec![chat(host)];
                state.selected_chat = Some(CHAT.into());
                state.sessions = vec![session(host)];
                if queue_view {
                    state.queue = vec![
                        row("q-plain", "Then run the whole engine suite once more", None),
                        row(
                            "q-soon",
                            "Check whether the nightly build is green now",
                            Some(now + 10 * 60_000),
                        ),
                        row(
                            "q-morning",
                            "Summarize what changed overnight and open a pull request",
                            Some(tomorrow_morning()),
                        ),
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
                            size(px(820.), px(520.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let composer = cx.new(|cx| composer::Composer::new(state, cx));
                        composer.update(cx, |composer, cx| {
                            if !queue_view {
                                composer.fixture_send_later_text(
                                    "Look at the failing Windows job again once the runner \
                                     image updates",
                                    cx,
                                );
                            }
                            match view.as_str() {
                                "queue" => {}
                                "row" => composer.fixture_open_send_menu(
                                    "later",
                                    Some("q-morning".into()),
                                    cx,
                                ),
                                "cloud" => composer.fixture_open_send_menu("later", None, cx),
                                page => composer.fixture_open_send_menu(page, None, cx),
                            }
                        });
                        cx.new(|_| Fixture { composer })
                    },
                )
                .expect("open the send later fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let file = dir.join(format!("send-later-{view}.png"));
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
