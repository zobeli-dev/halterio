//! What the agent waits on (docs/design/waiting.md): the "Waiting on" line at
//! the top of the composer dock. `--state` picks it: `ci` (default: CI on a
//! pull request, linked to its checks, while the turn runs), `you` (the agent
//! needs the person to turn on Computer Use; the link opens Settings), `plain`
//! (no link, the turn over), `watcher` (DAN-111: the agent set a `watch` for
//! its PR's merge and ended its turn), or `none`. `HALTERIO_PALETTE_LIGHT` shows the
//! light appearance; `--capture <dir>` saves `waiting-<state>.png` there and
//! quits. No engine runs and nothing is sent.
//!
//! `cargo run -p halterio-ui --example waiting-line-fixture --features waiting-line-fixture`
use chrono::{TimeDelta, Utc};
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry, WaitingReport};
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

fn entry(id: &str, role: MessageRole, text: &str) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: "t0".into(),
            text: text.into(),
        }],
        created_at: (Utc::now() - TimeDelta::minutes(5)).timestamp_millis(),
        device_id: DEVICE.into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

fn transcript(name: &str) -> Vec<SessionMessageEntry> {
    let mut entries = if name == "watcher" {
        vec![
            entry("u1", MessageRole::User, "Merge #4030 once it's approved"),
            entry(
                "a1",
                MessageRole::Assistant,
                "#4030 is set to merge once Consumer approves and the required checks pass. \
                 I'm watching for the merge and will pick up the deploy to Test & Accept then.",
            ),
        ]
    } else {
        vec![
            entry("u1", MessageRole::User, "Open a PR for the fix"),
            entry("a1", MessageRole::Assistant, "Opened #314. Waiting for CI."),
        ]
    };
    let report = match name {
        "none" => return entries,
        "you" => WaitingReport::validate(
            "you to turn on Computer Use",
            true,
            Some("halterio://settings/computer-use"),
        ),
        "plain" => WaitingReport::validate("the nightly release build", false, None),
        "watcher" => WaitingReport::validate(
            "the merge of PR #4030",
            false,
            Some("https://github.com/zobeli-dev/halterio/pull/4030"),
        ),
        _ => WaitingReport::validate(
            "CI on PR #314",
            false,
            Some("https://github.com/zobeli-dev/halterio/pull/314/checks"),
        ),
    }
    .unwrap();
    entries.push(report.entry("w1", Utc::now().timestamp_millis(), DEVICE));
    entries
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
    let working = name == "ci";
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
    let name = argument("--state").unwrap_or_else(|| "ci".into());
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
                state.sessions = vec![session(&name)];
                state.transcript = transcript(&name);
                state.transcript_replayed = true;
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
                .expect("open the waiting line fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let file = dir.join(format!("waiting-{name}.png"));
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
