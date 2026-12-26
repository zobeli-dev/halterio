//! The question panel for a Claude `AskUserQuestion` whose options carry
//! descriptions and a preview (a plan to approve). Click an option to see its
//! preview; Next submits. HALTERIO_PALETTE_LIGHT shows the light appearance.
//! Nothing is sent.
//!
//! HALTERIO_QUESTION_FORK (IM40) shows a database question answered two
//! ways: `offered` with the "Answer two ways" button, `armed` just armed,
//! `picked` with Postgres for the session and
//! SQLite for the fork, `dirty` the same with the uncommitted-changes note.
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_proto::{UserInputOptionDetail, UserInputQuestion};
use halterio_ui::*;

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
            let state = cx.new(|_| state::AppState::new());
            cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(820.), px(640.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    let composer = cx.new(|cx| composer::Composer::new(state, cx));
                    composer.update(cx, |composer, cx| match two_ways.as_deref() {
                        Some(mode) => {
                            composer.fixture_question(storage_question(), cx);
                            let picked = !matches!(mode, "armed" | "offered");
                            composer.fixture_two_ways(
                                mode != "offered",
                                picked.then_some(0),
                                picked.then_some(1),
                                mode == "dirty",
                                cx,
                            );
                        }
                        None => composer.fixture_question(questions(), cx),
                    });
                    cx.new(|_| Fixture { composer })
                },
            )
            .expect("open the question panel fixture");
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
    Ok(())
}
