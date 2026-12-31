//! Q11: the model picker's Account row, for a new Codex session on a
//! computer with two Codex accounts (the device's own, in use, and a work
//! one). Each account has its own models (DAN-119): `HALTERIO_ACCOUNT_STATE`
//! is `work` (the work account is picked and lacks the chosen model),
//! `loading` (picked, its list on its way) or `failed` (its list couldn't be
//! loaded). `HALTERIO_ACCOUNT_MENU` opens the row's choices;
//! `HALTERIO_ACCOUNT_LAST_LEVEL` picks the last reasoning level (Persistent);
//! `HALTERIO_PALETTE_LIGHT` the light appearance. No engine runs.
//! `--capture <file>` saves the window as a PNG there (outside the checkout)
//! and quits. On Linux, grab the window with `xwd` under Xvfb + openbox.
//!
//! `cargo run -p halterio-ui --example account-picker-fixture --features account-picker-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::*;

struct Fixture {
    pickers: Entity<pickers::Pickers>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .p(px(24.0))
            .flex()
            .flex_col()
            .justify_end()
            .child(
                div()
                    .relative()
                    .h(px(48.0))
                    .flex()
                    .items_center()
                    .child(self.pickers.clone()),
            )
    }
}

fn snapshot() -> halterio_proto::AgentAccountsSnapshot {
    serde_json::from_value(serde_json::json!({
        "accounts": [
            {
                "id": "0000000000000000", "harness": "codex",
                "email": "dana@personal.dev", "planLabel": "ChatGPT Plus", "active": true,
                "switchable": true, "authKind": "oauth",
            },
            {
                "id": "1122334455667788", "harness": "codex",
                "email": "dana@company.com", "planLabel": "ChatGPT Team", "active": false,
                "switchable": true, "authKind": "oauth", "savedAt": 4,
            },
        ],
        "warnings": [],
    }))
    .expect("fixture accounts")
}

const PERSONAL: &str = "0000000000000000";
const WORK: &str = "1122334455667788";

/// The personal plan has every model; the workspace allows four.
fn models(all: bool) -> Vec<halterio_proto::Model> {
    [
        ("gpt-6.3-astra", "GPT-6.3-Astra", false),
        ("gpt-6.2-astra", "GPT-6.2-Astra", false),
        ("gpt-6.2-sol", "GPT-6.2-Sol", true),
        ("gpt-6.1-terra", "GPT-6.1 Terra", true),
        ("gpt-6.1-sol", "GPT-6.1-Sol", true),
        ("gpt-6-astra", "GPT-6-Astra", false),
        ("gpt-6-sol", "GPT-6-Sol", false),
        ("gpt-6-luna", "GPT-6-Luna", true),
        ("gpt-5.6-luna", "GPT-5.6-Luna", false),
    ]
    .into_iter()
    .filter(|(_, _, work)| all || *work)
    .map(|(id, label, _)| {
        serde_json::from_value(serde_json::json!({
            "id": id, "label": label,
            "reasoningLevels": ["low", "medium", "high", "xhigh", "max"],
            // As Codex lists it, for this model only.
            "options": if id == "gpt-6.3-astra" {
                serde_json::json!([{
                    "id": "persistent", "label": "Persistent", "defaultChoice": "off",
                    "choices": [{"id": "off", "label": "Off"}, {"id": "on", "label": "On"}],
                }])
            } else {
                serde_json::json!([])
            },
        }))
        .expect("fixture model")
    })
    .collect()
}

/// The new session's account and which lists have loaded.
fn show(pickers: &mut pickers::Pickers, state: &str, cx: &mut Context<pickers::Pickers>) {
    let codex = halterio_proto::HarnessId::Codex;
    let mut lists = vec![(PERSONAL.to_owned(), models(true))];
    if state == "work" {
        lists.push((WORK.to_owned(), models(false)));
    }
    let account = (state != "personal").then_some(WORK);
    pickers.fixture_account_models(codex, "gpt-6.3-astra", account, lists, cx);
    if state == "failed" {
        pickers.fixture_usual_models(codex, models(true), cx);
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let account_state =
        std::env::var("HALTERIO_ACCOUNT_STATE").unwrap_or_else(|_| "personal".into());
    let open_menu = std::env::var_os("HALTERIO_ACCOUNT_MENU").is_some();
    let mut args = std::env::args_os().skip(1);
    let capture = args
        .find(|arg| arg == "--capture")
        .and_then(|_| args.next())
        .map(std::path::PathBuf::from);
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let prefs = settings::UiSettings::default();
            settings::init(prefs.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                prefs.ui_font_family.clone(),
                prefs.ui_font_size,
                prefs.terminal_font_family.clone(),
                prefs.terminal_font_size,
                prefs.code_font_family.clone(),
                prefs.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data, cx);
            appearance::init(
                if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                    appearance::AppearanceMode::Light
                } else {
                    appearance::AppearanceMode::Dark
                },
                prefs.theme_selection,
                prefs.accent,
                prefs.surface,
                cx,
            );
            composer::init(cx, prefs.composer_send_behavior);
            agent_usage::seed(snapshot(), cx);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.local_device_id = Some("local".into());
                s
            });
            let pickers = cx.new(|cx| {
                let mut pickers = pickers::Pickers::new(state, cx);
                pickers.fixture_compact_catalog(cx);
                show(&mut pickers, &account_state, cx);
                if std::env::var_os("HALTERIO_ACCOUNT_LAST_LEVEL").is_some() {
                    pickers.fixture_pick_last_level(cx);
                }
                pickers
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.0), px(40.0)),
                            size(px(900.0), px(620.0)),
                        ))),
                        ..Default::default()
                    },
                    |window, cx| {
                        pickers.update(cx, |pickers, cx| {
                            pickers.open_model_menu(window, cx);
                            if open_menu {
                                pickers.fixture_open_account_menu(cx);
                            }
                        });
                        cx.new(|_| Fixture { pickers })
                    },
                )
                .expect("open the account picker fixture");
            cx.activate(true);
            let Some(file) = capture else {
                return;
            };
            let window: gpui::AnyWindowHandle = window.into();
            cx.spawn(async move |cx| {
                let wait = cx
                    .background_executor()
                    .timer(std::time::Duration::from_secs(2));
                wait.await;
                let saved = window
                    .update(cx, |_, window, cx| {
                        window.draw(cx).clear();
                        window
                            .render_to_image()
                            .ok()
                            .is_some_and(|image| image.save(&file).is_ok())
                    })
                    .unwrap_or(false);
                println!("saved {}: {saved}", file.display());
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    Ok(())
}
