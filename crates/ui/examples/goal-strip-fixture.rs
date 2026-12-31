//! A session's goal at the composer (IM3, docs/design/goals.md): the strip
//! in the composer dock. `--state` picks it: `active` (default), `paused`
//! (you sent a message), `blocked` (the agent's own words), `budget` (the turn
//! budget ran out), `achieved`, `none` (no goal: the target button shows),
//! `armed` (Goal armed on that session: the tinted button and the "Goal" chip,
//! DAN-108) or `canvas` (the new-session canvas with Goal and Debug armed).
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>` saves
//! `goal-<state>.png` there and quits. No engine runs and nothing is sent.
//!
//! `cargo run -p halterio-ui --example goal-strip-fixture --features goal-strip-fixture`
use chrono::{TimeDelta, Utc};
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_proto::goals::{GoalPause, SessionGoal};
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

fn goal(name: &str) -> Option<SessionGoal> {
    let now = Utc::now();
    let mut goal = SessionGoal::new(
        CHAT,
        "Make every test in crates/engine pass on Linux and macOS",
        None,
        None,
        now - TimeDelta::minutes(47),
    );
    goal.turns_used = 6;
    match name {
        "none" | "armed" | "canvas" => return None,
        "paused" => goal.pause(GoalPause::UserMessage, now - TimeDelta::minutes(3)),
        "blocked" => {
            goal.summary = Some("I need a GitHub token to read the private CI logs".into());
            goal.pause(GoalPause::Blocked, now - TimeDelta::minutes(1));
        }
        "budget" => {
            goal.turns_used = 20;
            goal.pause(GoalPause::TurnBudget, now - TimeDelta::minutes(2));
        }
        "achieved" => goal.achieve(
            Some("All 1,214 engine tests pass on both platforms.".into()),
            now - TimeDelta::minutes(1),
        ),
        _ => {}
    }
    Some(goal)
}

fn chat() -> halterio_proto::Chat {
    serde_json::from_value(serde_json::json!({
        "id": CHAT, "deviceId": DEVICE, "title": "Fix the build", "archived": false,
        "createdAt": Utc::now() - TimeDelta::hours(1),
    }))
    .unwrap()
}

fn session(name: &str) -> Session {
    let now = Utc::now();
    let working = name == "active";
    Session {
        last_turn_outcome: Some(NativeTurnOutcome {
            status: DoneStatus::Completed,
            finished_at: now - TimeDelta::minutes(1),
            limit: None,
            retry: None,
        }),
        terminal_activity: None,
        last_completed_turn: None,
        chat_id: CHAT.into(),
        device_id: DEVICE.into(),
        status: if working {
            SessionStatus::Working
        } else {
            SessionStatus::Idle
        },
        started_at: working.then_some(now - TimeDelta::seconds(40)),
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
    let name = argument("--state").unwrap_or_else(|| "active".into());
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
                state.selected_chat = (name != "canvas").then(|| CHAT.into());
                state.sessions = vec![session(&name)];
                state.sidebar_preferences.goals = goal(&name).into_iter().collect();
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
                        let armed = matches!(name.as_str(), "armed" | "canvas");
                        let canvas = name == "canvas";
                        let composer = cx.new(|cx| {
                            let mut composer = composer::Composer::new(state, cx);
                            if armed {
                                composer.set_goal_mode(true, cx);
                                composer.prefill(
                                    "Make every test in crates/engine pass on Linux and macOS"
                                        .into(),
                                    cx,
                                );
                            }
                            if canvas {
                                composer.set_debug_mode(true, cx);
                            }
                            composer
                        });
                        cx.new(|_| Fixture { composer })
                    },
                )
                .expect("open the goal strip fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let file = dir.join(format!("goal-{name}.png"));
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
