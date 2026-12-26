//! Settings → Accounts with an agent's sign-in dialog open
//! (docs/design/agent-sign-in.md §3): Claude Code's by default, waiting on the
//! browser, with the way to paste a code instead. `HALTERIO_SIGN_IN_PASTE`
//! shows the paste step; `HALTERIO_SIGN_IN_DEVICE_CODE` Codex signing in on
//! another computer with a device code (§3.2); `HALTERIO_SIGN_IN_AGENT` picks
//! another agent: `pi` (ChatGPT, pasting the browser's address) or
//! `opencode-copilot` (a device code) (§3.3). `HALTERIO_ACCOUNTS_ROWS` shows
//! Claude accounts as config homes instead (the device's own login in use,
//! another account, one that has to sign in again), and
//! `HALTERIO_ACCOUNTS_MENU=<row id>` opens that row's `⋯` menu;
//! `HALTERIO_ACCOUNTS_COMPUTER` a Cloud computer's Claude Code card on
//! Providers: its own sign-in, the Claude plan token and the API key kept
//! for every Cloud machine, and Add account, Use my Claude plan and Add API
//! key side by side (`computer-card.png`);
//! `HALTERIO_PALETTE_LIGHT` the light appearance. `--capture <dir>` saves
//! `[<agent>-]sign-in-browser.png` (`…-paste.png`, `sign-in-device-code.png`,
//! `accounts-rows.png`, `accounts-menu-<id>.png`) there and quits. No engine
//! runs and no browser opens.
//!
//! `cargo run -p halterio-ui --example account-sign-in-fixture --features account-sign-in-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_ui::*;

/// The page over the app's background, as Settings shows it.
struct Fixture {
    page: Entity<settings::accounts::AccountsPage>,
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .child(self.page.clone())
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let paste = std::env::var_os("HALTERIO_SIGN_IN_PASTE").is_some();
    let device_code = std::env::var_os("HALTERIO_SIGN_IN_DEVICE_CODE").is_some();
    let rows = std::env::var_os("HALTERIO_ACCOUNTS_ROWS").is_some();
    let computer = std::env::var_os("HALTERIO_ACCOUNTS_COMPUTER").is_some();
    let menu = std::env::var("HALTERIO_ACCOUNTS_MENU").ok();
    let agent = std::env::var("HALTERIO_SIGN_IN_AGENT").unwrap_or_default();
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
            composer::init(cx, settings.composer_send_behavior);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.local_device_id = Some("dev-laptop".into());
                // The computer the device-code sign-in runs on, and a Cloud
                // computer.
                s.devices = ["dev-laptop", "dev-studio", "dev-cc"]
                    .into_iter()
                    .zip(["MacBook Pro", "Studio", "Cloud computer"])
                    .map(|(id, name)| halterio_proto::Device {
                        id: id.into(),
                        name: name.into(),
                        platform: "linux".into(),
                        last_seen_at: Some(chrono::Utc::now()),
                        created_at: None,
                        version: None,
                        cursor_sdk_version: None,
                        capabilities: vec![],
                    })
                    .collect();
                s.cloud_computer_devices = [("dev-cc".to_string(), "Cloud computer".to_string())]
                    .into_iter()
                    .collect();
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(640.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let page = cx.new(|cx| {
                            if computer {
                                let mut page = settings::accounts::AccountsPage::new_embedded(
                                    state,
                                    Some("dev-cc".into()),
                                    HarnessId::ClaudeCode,
                                    cx,
                                );
                                page.fixture_accounts(computer_card(), None, cx);
                                return page;
                            }
                            let mut page = settings::accounts::AccountsPage::new(state, cx);
                            match agent.as_str() {
                                _ if rows => page.fixture_accounts(claude_homes(), menu.clone(), cx),
                                _ if device_code => page.fixture_codex_device_code(cx),
                                "pi" => page.fixture_sign_in(
                                    HarnessId::Pi,
                                    Some("openai-codex"),
                                    "https://auth.openai.com/oauth/authorize?response_type=code\
                                     &redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback\
                                     &state=fixture",
                                    true,
                                    paste,
                                    None,
                                    cx,
                                ),
                                "opencode-copilot" => page.fixture_sign_in(
                                    HarnessId::Opencode,
                                    Some("github-copilot"),
                                    "https://github.com/login/device",
                                    false,
                                    false,
                                    Some("6482-0F8E"),
                                    cx,
                                ),
                                _ => page.fixture_claude_sign_in(paste, cx),
                            }
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the sign-in fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let step = match (&menu, rows, device_code, paste) {
                    _ if computer => "computer-card".to_string(),
                    (Some(id), true, _, _) => format!("accounts-menu-{id}"),
                    (None, true, _, _) => "accounts-rows".to_string(),
                    (_, false, true, _) => "sign-in-device-code".to_string(),
                    (_, false, false, true) => "sign-in-paste".to_string(),
                    (_, false, false, false) => "sign-in-browser".to_string(),
                };
                let name = match agent.as_str() {
                    "" => step,
                    agent => format!("{agent}-{step}"),
                };
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(dir.join(format!("{name}.png"))).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}

/// Claude Code's accounts as config homes: the device's own login in use,
/// another signed-in account, and a saved login from before the upgrade
/// that has to sign in again.
fn claude_homes() -> halterio_proto::AgentAccountsSnapshot {
    let window = |label: &str, used: f32| {
        serde_json::json!({
            "label": label,
            "usedFraction": used,
            "resetsAt": "2030-01-01T00:00:00Z",
        })
    };
    serde_json::from_value(serde_json::json!({
        "accounts": [
            {
                "id": "0000000000000000", "harness": "claude-code",
                "email": "dana@personal.dev", "planLabel": "Max 20×", "active": true,
                "switchable": true, "deviceLogin": true, "authKind": "oauth",
                "usageWindows": [window("Session", 0.42), window("Week", 0.18)],
            },
            {
                "id": "6f1d2c3b4a596877", "harness": "claude-code",
                "email": "dana@company.com", "planLabel": "Team", "active": false,
                "switchable": true, "authKind": "oauth", "savedAt": 1,
                "usageWindows": [window("Session", 0.71), window("Week", 0.3)],
            },
            {
                "id": "a1b2c3d4e5f60718", "harness": "claude-code",
                "email": "dana@oldjob.com", "planLabel": "Max 5×", "active": false,
                "switchable": false, "signInNeeded": true, "authKind": "oauth",
                "savedAt": 2, "usageWindows": [],
            },
            {
                "id": "1122334455667788", "harness": "codex",
                "email": "dana@personal.dev", "planLabel": "Plus", "active": true,
                "switchable": true, "authKind": "oauth", "savedAt": 3,
                "usageWindows": [window("Session", 0.12)],
            },
        ],
        "warnings": [],
    }))
    .expect("fixture accounts")
}

/// A Cloud computer's Claude Code card: the machine's own login, in use, and
/// what the engine adds for every Cloud machine, which the sign-in outranks:
/// the Claude plan token and an API key.
fn computer_card() -> halterio_proto::AgentAccountsSnapshot {
    serde_json::from_value(serde_json::json!({
        "accounts": [
            {
                "id": "0000000000000000", "harness": "claude-code",
                "email": "dana@personal.dev", "planLabel": "Max 20×", "active": true,
                "switchable": true, "deviceLogin": true, "authKind": "oauth",
                "usageWindows": [{"label": "Session", "usedFraction": 0.42, "resetsAt": "2030-01-01T00:00:00Z"}],
            },
            {
                "id": "anthropic-key:p1", "harness": "claude-code",
                "displayName": "Claude plan …9fK2", "planLabel": "All Cloud machines",
                "active": false, "switchable": true, "authKind": "oauth", "savedAt": 3,
                "usageWindows": [],
            },
            {
                "id": "anthropic-key:k1", "harness": "claude-code",
                "displayName": "Anthropic API key …x7Qa", "planLabel": "All Cloud machines",
                "active": false, "switchable": true, "authKind": "api-key", "savedAt": 2,
                "usageWindows": [],
            },
        ],
        "warnings": [],
    }))
    .expect("fixture accounts")
}
