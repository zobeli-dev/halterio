//! Q11: Settings → Usage on made-up accounts (two Claude Code accounts and
//! one that has to sign in again, two Codex accounts, Cursor), each window
//! with its reset time and pace. `HALTERIO_USAGE_CARD` shows the footer's
//! usage card instead, with its "All usage" row; `HALTERIO_PALETTE_LIGHT`
//! the light appearance. No engine runs. On Linux, grab the window with
//! `xwd` under Xvfb + openbox (render_to_image isn't implemented there).
//!
//! `cargo run -p halterio-ui --example usage-page-fixture --features usage-page-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::*;

struct Fixture {
    page: gpui::AnyView,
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

/// Usage made up relative to now, so the reset times and paces read right.
fn snapshot() -> halterio_proto::AgentAccountsSnapshot {
    let now = chrono::Utc::now();
    let window = |label: &str, used: f32, resets_in_hours: i64| {
        serde_json::json!({
            "label": label,
            "usedFraction": used,
            "resetsAt": (now + chrono::Duration::hours(resets_in_hours)).to_rfc3339(),
        })
    };
    let fetched = now.timestamp_millis() - 4 * 60 * 1000;
    serde_json::from_value(serde_json::json!({
        "accounts": [
            {
                "id": "0000000000000000", "harness": "claude-code",
                "email": "dana@personal.dev", "planLabel": "Max 20×", "active": true,
                "switchable": true, "deviceLogin": true, "authKind": "oauth",
                "usageFetchedAt": fetched,
                "usageWindows": [window("Session", 0.42, 3), window("Week", 0.71, 80)],
            },
            {
                "id": "6f1d2c3b4a596877", "harness": "claude-code",
                "email": "dana@company.com", "planLabel": "Team", "active": false,
                "switchable": true, "authKind": "oauth", "savedAt": 1,
                "usageFetchedAt": fetched,
                "usageWindows": [window("Session", 0.12, 4), window("Week", 0.2, 100)],
            },
            {
                "id": "a1b2c3d4e5f60718", "harness": "claude-code",
                "email": "dana@oldjob.com", "planLabel": "Max 5×", "active": false,
                "switchable": false, "signInNeeded": true, "authKind": "oauth",
                "savedAt": 2, "usageWindows": [],
            },
            {
                "id": "0000000000000000", "harness": "codex",
                "email": "dana@personal.dev", "planLabel": "ChatGPT Plus", "active": true,
                "switchable": true, "authKind": "oauth", "savedAt": 3,
                "usageFetchedAt": fetched,
                "usageWindows": [window("Session", 1.0, 2), window("Week", 0.55, 60)],
            },
            {
                "id": "1122334455667788", "harness": "codex",
                "email": "dana@company.com", "planLabel": "ChatGPT Team", "active": false,
                "switchable": true, "authKind": "oauth", "savedAt": 4,
                "usageFetchedAt": fetched,
                "usageWindows": [window("Session", 0.05, 4), window("Week", 0.1, 140)],
            },
            {
                "id": "9988776655443322", "harness": "cursor",
                "email": "dana@personal.dev", "planLabel": "Pro", "active": true,
                "switchable": true, "authKind": "api-key", "savedAt": 5,
                "usageFetchedAt": fetched,
                "usageWindows": [window("Month", 0.34, 24 * 18)],
            },
        ],
        "warnings": [],
    }))
    .expect("fixture accounts")
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let card = std::env::var_os("HALTERIO_USAGE_CARD").is_some();
    if card {
        // The card opens itself on this knob (the shell's capture family).
        unsafe { std::env::set_var("HALTERIO_OPEN_USAGE", "1") };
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
            composer::init(cx, settings.composer_send_behavior);
            agent_usage::seed(snapshot(), cx);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.local_device_id = Some("local".into());
                s
            });
            cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(900.), px(720.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    let page: gpui::AnyView = if card {
                        let usage: Entity<agent_usage::AgentUsage> =
                            cx.new(|cx| agent_usage::AgentUsage::new(state, cx));
                        cx.new(|_| CardHost { usage }).into()
                    } else {
                        cx.new(|cx| {
                            let mut page = settings::usage::UsagePage::new(state, cx);
                            page.fixture_loaded();
                            page
                        })
                        .into()
                    };
                    cx.new(|_| Fixture { page })
                },
            )
            .expect("open the usage fixture");
            cx.activate(true);
        });
    Ok(())
}

/// The footer button at the bottom left, as the sidebar shows it; its card
/// opens above it.
struct CardHost {
    usage: Entity<agent_usage::AgentUsage>,
}

impl Render for CardHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .p(px(16.0))
            .child(
                div()
                    .w(px(420.0))
                    .flex()
                    .justify_end()
                    .child(self.usage.clone()),
            )
    }
}
