//! The question panel for a Claude `AskUserQuestion` whose options carry
//! descriptions and a preview (a plan to approve). Click an option to see its
//! preview; Submit answers. HALTERIO_PALETTE_LIGHT shows the light appearance.
//! Nothing is sent.
//!
//! HALTERIO_QUESTION_FORK (IM40) shows a database question answered two
//! ways: `offered` with the "Answer two ways" button, `armed` just armed,
//! `picked` with Postgres for the session and
//! SQLite for the fork, `dirty` the same with the uncommitted-changes note.
//! HALTERIO_QUESTION_REVIEW picks the first plan and pages down to review it.
//! HALTERIO_QUESTION_OVERRIDE types its text just after a numbered pick, while
//! an ordinary question's automatic advance is still pending.
//!
//! `HALTERIO_FIXTURE_SIZE=640x480` and `HALTERIO_FIXTURE_LARGE=1` exercise
//! the minimum app window and largest UI font. `--capture <dir>` saves a PNG.
mod interaction_fixture;

use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px,
};
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use halterio_proto::{UserInputOptionDetail, UserInputQuestion};
use halterio_ui::*;

struct Fixture {
    composer: Entity<composer::Composer>,
}

impl Render for Fixture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(typography::font_size(cx).pixels()));
        self.composer.update(cx, |composer, cx| {
            composer.set_available_width(f32::from(window.viewport_size().width), cx);
        });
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

const PLAN: &str = "1. Add OpenCode config detection
   - read ~/.config/opencode/opencode.json
   - surface providers in the model picker

2. Wire the settings pane
   - toggle per provider
   - persist to UiSettings

3. Tests
   - parse fixtures for every config shape";

fn questions() -> Vec<UserInputQuestion> {
    vec![UserInputQuestion {
        id: "plan".into(),
        header: "Plan".into(),
        question: "Today's plan (open the preview). OK to start?".into(),
        options: vec!["Yes, go (Recommended)".into(), "Change something".into()],
        option_details: vec![
            UserInputOptionDetail {
                description: Some("Start with the OpenCode config, then the settings pane.".into()),
                preview: Some(PLAN.into()),
            },
            UserInputOptionDetail {
                description: Some("Tell me what to reorder or drop before I start.".into()),
                preview: None,
            },
        ],
        multi_select: false,
        prefill: None,
        multiline: false,
    }]
}

fn storage_question() -> Vec<UserInputQuestion> {
    let detail = |text: &str| UserInputOptionDetail {
        description: Some(text.into()),
        preview: None,
    };
    vec![UserInputQuestion {
        id: "storage".into(),
        header: "Storage".into(),
        question: "Which database should I use for the sync log?".into(),
        options: vec!["Postgres".into(), "SQLite".into(), "Plain files".into()],
        option_details: vec![
            detail("A server we already run; best for many writers."),
            detail("One file next to the app; nothing to operate."),
            detail("Append-only JSON lines; simplest, no queries."),
        ],
        multi_select: false,
        prefill: None,
        multiline: false,
    }]
}

fn main() -> anyhow::Result<()> {
    let two_ways = std::env::var("HALTERIO_QUESTION_FORK").ok();
    let review = std::env::var_os("HALTERIO_QUESTION_REVIEW").is_some();
    let typed = std::env::var("HALTERIO_QUESTION_OVERRIDE").ok();
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let settings = interaction_fixture::settings();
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
            let state = cx.new(|_| state::AppState::new());
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            interaction_fixture::viewport(820., 640.),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let composer = cx.new(|cx| composer::Composer::new(state.clone(), cx));
                        if let Some(mode) = two_ways.as_deref() {
                            composer.update(cx, |composer, cx| {
                                composer.fixture_question(storage_question(), cx);
                                let picked = !matches!(mode, "armed" | "offered");
                                composer.fixture_two_ways(
                                    mode != "offered",
                                    picked.then_some(0),
                                    picked.then_some(1),
                                    mode == "dirty",
                                    cx,
                                );
                            });
                        } else {
                            // Exercise the same pending input path as the session transcript.
                            state.update(cx, |state, cx| {
                                state.selected_chat = Some("demo".into());
                                state.transcript = vec![SessionMessageEntry {
                                    id: "agent".into(),
                                    role: MessageRole::Assistant,
                                    parts: vec![MessagePart::Input {
                                        id: "input".into(),
                                        request_id: "plan".into(),
                                        questions: if typed.is_some() && !review {
                                            storage_question()
                                        } else {
                                            questions()
                                        },
                                        resolved: false,
                                    }],
                                    created_at: 0,
                                    device_id: "local".into(),
                                    status: Some(MessageStatus::Streaming),
                                    continuation_of: None,
                                    duration_ms: None,
                                }];
                                cx.notify();
                            });
                        }
                        cx.new(|_| Fixture { composer })
                    },
                )
                .expect("open the question panel fixture");
            let handle = gpui::AnyWindowHandle::from(window);
            if (review || typed.is_some()) && two_ways.is_none() {
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(500))
                        .await;
                    handle
                        .update(cx, |_, w, cx| {
                            for key in ["1"].into_iter().chain(review.then_some("pagedown")) {
                                let keystroke = gpui::Keystroke::parse(key).unwrap();
                                w.dispatch_event(
                                    gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                                        keystroke: keystroke.clone(),
                                        is_held: false,
                                        prefer_character_input: false,
                                    }),
                                    cx,
                                );
                                w.dispatch_event(
                                    gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                                    cx,
                                );
                            }
                        })
                        .unwrap();
                    if let Some(text) = typed {
                        window
                            .update(cx, |fixture, _, cx| {
                                fixture
                                    .composer
                                    .update(cx, |composer, cx| composer.prefill(text, cx));
                            })
                            .unwrap();
                    }
                })
                .detach();
            }
            interaction_fixture::capture(handle, "question-panel", 1200, cx);
            cx.activate(true);
        });
    Ok(())
}
