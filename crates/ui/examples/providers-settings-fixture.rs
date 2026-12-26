//! Settings → Providers, isolated, with no engine: Hermes installing (an
//! install the engine reports, started before the page opened) while Pi
//! installs from the page, Antigravity installed but not signed in, Claude
//! Code needing a new sign-in, Codex signed in, Devin not installed.
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance.
//!
//! `--capture <dir>` saves `providers.png` there and quits.
//!
//! `cargo run -p halterio-ui --example providers-settings-fixture --features providers-settings-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_engine::registry::HarnessDescriptor;
use halterio_proto::{AgentAccount, AgentAccountsSnapshot, HarnessId, SteeringMode};
use halterio_ui::*;

struct Fixture {
    page: Entity<settings::harnesses::HarnessesPage>,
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

fn descriptor(id: HarnessId, name: &str, installed: bool, installing: bool) -> HarnessDescriptor {
    HarnessDescriptor {
        id,
        name: name.into(),
        supports_steering: true,
        enforces_sandbox: false,
        steering_mode: SteeringMode::TurnBoundary,
        reasoning_levels: Vec::new(),
        installed,
        can_install: true,
        enabled: Some(installed),
        installing,
    }
}

fn account(harness: HarnessId, email: &str, sign_in_needed: bool) -> AgentAccount {
    AgentAccount {
        id: format!("{harness:?}"),
        harness,
        email: Some(email.into()),
        plan_label: None,
        active: true,
        usage_windows: vec![],
        usage_fetched_at: None,
        usage_error: None,
        display_name: None,
        organization: None,
        auth_kind: None,
        switchable: true,
        saved_at: None,
        provider: None,
        sign_in_needed,
        device_login: true,
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let capture = {
        let mut args = std::env::args();
        args.find(|arg| arg == "--capture")
            .and_then(|_| args.next())
            .map(std::path::PathBuf::from)
    };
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
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(760.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let state = cx.new(|_| state::AppState::new());
                        let page = cx.new(|cx| {
                            let mut page = settings::harnesses::HarnessesPage::new(state, cx);
                            page.fixture_rows(
                                vec![
                                    descriptor(HarnessId::ClaudeCode, "Claude Code", true, false),
                                    descriptor(HarnessId::Codex, "Codex", true, false),
                                    descriptor(HarnessId::Antigravity, "Antigravity", true, false),
                                    descriptor(HarnessId::Hermes, "Hermes", false, true),
                                    descriptor(HarnessId::Pi, "Pi", false, false),
                                    descriptor(HarnessId::Devin, "Devin", false, false),
                                ],
                                AgentAccountsSnapshot {
                                    accounts: vec![
                                        account(HarnessId::ClaudeCode, "me@example.com", true),
                                        account(HarnessId::Codex, "me@example.com", false),
                                    ],
                                    warnings: vec![],
                                    project_accounts: vec![],
                                },
                                &[HarnessId::Pi],
                                cx,
                            );
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the Providers fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        match w.render_to_image() {
                            Ok(image) => {
                                if let Err(err) = image.save(dir.join("providers.png")) {
                                    eprintln!("couldn't save the capture: {err}");
                                }
                            }
                            Err(err) => eprintln!("couldn't capture the window: {err}"),
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}
