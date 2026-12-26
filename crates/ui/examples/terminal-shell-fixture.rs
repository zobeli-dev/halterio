//! Settings → General → Terminal, isolated: the shell new terminal tabs run
//! on a Windows device. `--state` picks the scene: `local` (default; this
//! device is a Windows PC with PowerShell 7 and WSL, PowerShell chosen),
//! `remote` (this Mac, two Windows PCs, no WSL on the first) or `saving` (a
//! choice on its way). `--open` opens the shell menu. `HALTERIO_PALETTE_LIGHT`
//! shows the light appearance; `--capture <dir>` saves
//! `terminal-shell-<state>.png` there and quits. No engine runs.
//!
//! `cargo run -p halterio-ui --example terminal-shell-fixture --features terminal-shell-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_engine::terminal_shell::{TerminalShell, TerminalShellOption, TerminalShellStatus};
use halterio_ui::*;

fn device(id: &str, name: &str, platform: &str, minutes: i64) -> halterio_proto::Device {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "name": name,
        "platform": platform,
        "lastSeenAt": chrono::Utc::now(),
        "createdAt": chrono::Utc::now() - chrono::TimeDelta::minutes(minutes),
    }))
    .unwrap()
}

fn option(shell: TerminalShell, program: &str) -> TerminalShellOption {
    TerminalShellOption {
        shell,
        program: program.into(),
    }
}

struct Fixture {
    card: Entity<settings::terminal_shell::TerminalShellCard>,
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(
                div()
                    .w_full()
                    .max_w(px(720.))
                    .mx_auto()
                    .px(px(24.))
                    .pt(px(8.))
                    .child(self.card.clone()),
            )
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
    let scene = argument("--state").unwrap_or_else(|| "local".into());
    let open = std::env::args().any(|arg| arg == "--open");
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
            let remote = scene == "remote";
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                if remote {
                    s.local_device_id = Some("dev-laptop".into());
                    s.devices = vec![
                        device("dev-laptop", "MacBook Pro", "macos", 90),
                        device("dev-tower", "Gaming PC", "windows", 60),
                        device("dev-surface", "Surface", "windows", 30),
                    ];
                } else {
                    s.local_device_id = Some("dev-pc".into());
                    s.devices = vec![
                        device("dev-pc", "Workstation", "windows", 60),
                        device("dev-laptop", "MacBook Pro", "macos", 30),
                    ];
                }
                s
            });
            let status = if remote {
                TerminalShellStatus {
                    shell: TerminalShell::CommandPrompt,
                    supported: true,
                    options: vec![
                        option(TerminalShell::CommandPrompt, r"C:\WINDOWS\system32\cmd.exe"),
                        option(
                            TerminalShell::PowerShell,
                            r"C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe",
                        ),
                    ],
                }
            } else {
                TerminalShellStatus {
                    shell: TerminalShell::PowerShell,
                    supported: true,
                    options: vec![
                        option(TerminalShell::CommandPrompt, r"C:\WINDOWS\system32\cmd.exe"),
                        option(
                            TerminalShell::PowerShell,
                            r"C:\Program Files\PowerShell\7\pwsh.exe (PowerShell 7)",
                        ),
                        option(TerminalShell::Wsl, r"C:\WINDOWS\System32\wsl.exe"),
                    ],
                }
            };
            let saving = scene == "saving";
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(760.), px(if open { 360. } else { 180. })),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let card = cx.new(|cx| {
                            let mut card =
                                settings::terminal_shell::TerminalShellCard::new(state, cx);
                            card.show_status(status, cx);
                            if saving {
                                card.fixture_saving(cx);
                            }
                            if open {
                                card.fixture_open_menu(cx);
                            }
                            card
                        });
                        cx.new(|_| Fixture { card })
                    },
                )
                .expect("open the terminal shell fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let suffix = if open { "-open" } else { "" };
                let file = dir.join(format!("terminal-shell-{scene}{suffix}.png"));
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
