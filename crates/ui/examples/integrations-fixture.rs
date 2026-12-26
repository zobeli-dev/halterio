//! Settings → Integrations, isolated (the Halterio bot, docs/design/halterio-bot.md
//! §11.6). `--scene` picks what is shown: `not-linked` (default: neither account
//! linked, tasks on the Cloud computer, none yet), `linked` (Linear and GitHub linked,
//! tasks on the Studio), `off` (the bot switched off on Halterio's servers: "Not
//! available yet") or `tasks` (linked, with recent tasks in every state).
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>` saves
//! `integrations-<scene>.png` there and quits. No engine runs.
//!
//! `cargo run -p halterio-ui --example integrations-fixture --features ui-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_proto::HarnessId;
use halterio_proto::bot_account::{
    BotAccountSettings, BotGithub, BotGithubLink, BotLinear, BotLinearLink, BotTaskRecord,
    BotTaskState,
};
use halterio_proto::bot_tasks::{BotTaskSettings, BotTaskSettingsStatus};
use halterio_ui::*;

struct Fixture {
    page: Entity<settings::integrations::IntegrationsPage>,
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(self.page.clone())
    }
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

const NOW_MS: i64 = 1_797_000_000_000;

fn account(scene: &str) -> BotAccountSettings {
    let linked = scene == "linked" || scene == "tasks";
    BotAccountSettings {
        intake: scene != "off",
        target: if linked {
            "studio".into()
        } else {
            "cloud".into()
        },
        linear: BotLinear {
            available: true,
            links: if linked {
                vec![BotLinearLink {
                    organization_id: "org-zobeli".into(),
                    organization_name: Some("Zobeli".into()),
                    user_id: "u-dana".into(),
                    user_name: Some("Dana".into()),
                    installed: true,
                    linked_at: 0,
                }]
            } else {
                Vec::new()
            },
        },
        github: BotGithub {
            linked: linked.then(|| BotGithubLink {
                id: 7,
                login: "dana".into(),
                linked_at: 0,
            }),
            install_url: Some("https://github.com/apps/halterio/installations/new".into()),
        },
        connect_url: None,
    }
}

fn task(
    id: &str,
    source: &str,
    title: &str,
    state: BotTaskState,
    computer: &str,
    minutes_ago: i64,
) -> BotTaskRecord {
    BotTaskRecord {
        id: id.into(),
        source: source.into(),
        conversation: String::new(),
        title: title.into(),
        state,
        computer: computer.into(),
        computer_id: None,
        created_at: NOW_MS - (minutes_ago + 5) * 60_000,
        updated_at: chrono::Utc::now().timestamp_millis() - minutes_ago * 60_000,
        done_at: None,
        chat_id: None,
        session_url: None,
        pull_request_url: None,
        outcome: None,
        thread_url: None,
    }
}

fn tasks(scene: &str) -> Vec<BotTaskRecord> {
    if scene != "tasks" {
        return Vec::new();
    }
    let mut done = task(
        "t2",
        "github",
        "zobeli-dev/halterio#512 Flaky upload test",
        BotTaskState::Finished,
        "studio",
        95,
    );
    done.pull_request_url = Some("https://github.com/zobeli-dev/halterio/pull/513".into());
    let mut failed = task(
        "t4",
        "linear",
        "DAN-90 Retry with backoff on 429s",
        BotTaskState::Failed,
        "old-laptop",
        60 * 26,
    );
    failed.outcome = Some("Your computer is offline".into());
    vec![
        task(
            "t1",
            "linear",
            "DAN-117 Fix the login button on narrow windows",
            BotTaskState::Running,
            "studio",
            3,
        ),
        task(
            "t3",
            "linear",
            "DAN-121 Which project is the billing page in?",
            BotTaskState::Asking,
            "cloud",
            40,
        ),
        done,
        failed,
    ]
}

fn local() -> BotTaskSettingsStatus {
    BotTaskSettingsStatus {
        settings: BotTaskSettings {
            enabled: true,
            confirm_first: false,
            ..BotTaskSettings::defaults(false)
        },
        cloud_computer: false,
        default_agent: HarnessId::ClaudeCode,
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let scene = argument("--scene").unwrap_or_else(|| "not-linked".into());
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
            composer::init(cx, settings.composer_send_behavior);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.local_device_id = Some("studio".into());
                let device = |id: &str, name: &str| {
                    serde_json::from_value(serde_json::json!({
                        "id": id,
                        "name": name,
                        "platform": "macos",
                        "lastSeenAt": chrono::Utc::now(),
                    }))
                    .unwrap()
                };
                s.devices = vec![device("studio", "Studio"), device("mini", "Mac mini")];
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(860.), px(980.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let scene = scene.clone();
                        let page = cx.new(|cx| {
                            let mut page = settings::integrations::IntegrationsPage::new(state, cx);
                            page.show_fixture(account(&scene), tasks(&scene), Some(local()), cx);
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the integrations fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let file = dir.join(format!("integrations-{scene}.png"));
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
