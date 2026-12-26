//! The session card's git row: the production Shell over a real in-process
//! engine, on a session whose folder is a real clone of a bare remote.
//!
//! It captures, in order:
//! - `git-pull`: `main`, clean, two commits behind `origin/main`: "Pull ↓2";
//! - `git-pull-open`: the same with the chevron's list open;
//! - `git-commit-push`: on a branch of its own with uncommitted changes:
//!   "Commit & push";
//! - `git-commit-push-open`: the same with the list open.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance. `--capture <dir>`
//! saves `<name>-<dark|light>.png` there (outside the checkout) and quits.
//!
//! `cargo run -p halterio-ui --example session-git-fixture --features ui-fixture -- --capture /tmp/git-row`
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_ui::*;
use serde_json::json;

const CHAT: &str = "git-row";

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

fn git(cwd: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn identity(cwd: &Path) {
    for (key, value) in [
        ("user.name", "Fixture"),
        ("user.email", "fixture@example.com"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", "/dev/null"),
    ] {
        git(cwd, &["config", key, value]);
    }
}

/// `<temp>/portal`, a clone of `<temp>/remote.git` two commits behind it.
fn behind_clone(temp: &Path) -> std::path::PathBuf {
    let seed = temp.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q", "-b", "main"]);
    identity(&seed);
    std::fs::write(seed.join("README.md"), "# portal\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-q", "-m", "Start"]);
    let remote = temp.join("remote.git");
    git(
        temp,
        &["clone", "-q", "--bare", "seed", remote.to_str().unwrap()],
    );
    let project = temp.join("portal");
    git(
        temp,
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            project.to_str().unwrap(),
        ],
    );
    identity(&project);
    let other = temp.join("other");
    git(
        temp,
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    identity(&other);
    for file in ["api.ts", "admin.ts"] {
        std::fs::write(other.join(file), "export {};\n").unwrap();
        git(&other, &["add", file]);
        git(&other, &["commit", "-q", "-m", &format!("Add {file}")]);
    }
    git(&other, &["push", "-q", "origin", "main"]);
    project
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let light = std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some();
    let capture = argument("--capture").map(std::path::PathBuf::from);
    if let Some(dir) = &capture {
        std::fs::create_dir_all(dir)?;
        let dir = dir.canonicalize()?;
        let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()?;
        anyhow::ensure!(
            !dir.starts_with(&repository),
            "Captures must stay outside the repository"
        );
    }
    let temp = tempfile::tempdir()?;
    let project = behind_clone(&temp.path().canonicalize()?);
    let project_path = project.to_string_lossy().into_owned();
    let runtime = tokio::runtime::Runtime::new()?;
    let core = Arc::new(runtime.block_on(async {
        halterio_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(halterio_engine::default_registry()),
            halterio_proto::HarnessId::ClaudeCode,
            None,
        )
    })?);
    core.workspace.create_space(
        "portal",
        &core.device_id,
        &project_path,
        Some("portal".into()),
        false,
    )?;
    core.workspace.create_chat(
        CHAT,
        Some("portal"),
        Some(&core.device_id),
        Some(halterio_proto::ChatConfig {
            harness: halterio_proto::HarnessId::ClaudeCode,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            sandbox: halterio_proto::SandboxLevel::WorkspaceWrite,
            account: None,
        }),
        Some(project_path.clone()),
    )?;
    core.workspace.rename_chat(CHAT, "Tidy the admin screens")?;
    core.workspace.set_chat_branch(CHAT, "main")?;
    let ipc_port = port();
    let data = temp.path().join("ui");
    std::fs::create_dir(&data)?;
    let _ipc = runtime.block_on(halterio_engine::serve_ipc(
        ipc_port,
        &data,
        core.rpc_service(),
    ))?;
    let boot = EngineBootConfig {
        data_dir: data.clone(),
        ipc_port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: halterio_proto::HarnessId::ClaudeCode,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
    let device = core.device_id.clone();
    let render_core = core.clone();

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let mut settings = settings::UiSettings::default();
            settings.sidebar_width = 260.0;
            settings.session_info_hidden = false;
            settings.surface = halterio_theme::SurfacePreference::Opaque;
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
                if light {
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
            terminal::panel::init(cx);
            app_menus::init(cx);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.fixture_attachment_engine(handle);
                s.connection = halterio_proto::view::ConnectionStatus::Ready;
                s.workspace_scope = Some(halterio_proto::WorkspaceScope::Development);
                s.local_device_id = Some(device.clone());
                s.devices = vec![
                    serde_json::from_value(json!({"id": device, "name": "macbook-pro-daniels",
                    "platform": std::env::consts::OS, "lastSeenAt": null}))
                    .unwrap(),
                ];
                s.chats = render_core.workspace.read_chats().unwrap();
                s.spaces = render_core.workspace.read_spaces().unwrap();
                s.selected_chat = Some(CHAT.into());
                s.selected_space = Some("portal".into());
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(20.), px(40.)),
                            size(px(1400.), px(760.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            cx.activate(true);
            let capturing = capture.is_some();
            if !capturing {
                cx.on_window_closed(|cx, _| cx.quit()).detach();
            }
            let tone = if light { "light" } else { "dark" };
            cx.spawn(async move |cx| {
                let executor = cx.background_executor().clone();
                let wait = |ms: u64| executor.timer(Duration::from_millis(ms));
                let any: gpui::AnyWindowHandle = window.into();
                let shot = |name: &str, cx: &mut gpui::AsyncApp| {
                    let Some(dir) = capture.clone() else {
                        return;
                    };
                    let file = dir.join(format!("{name}-{tone}.png"));
                    let saved = any
                        .update(cx, |_, w, cx| {
                            w.draw(cx).clear();
                            w.render_to_image()
                                .ok()
                                .is_some_and(|image| image.save(&file).is_ok())
                        })
                        .unwrap_or(false);
                    if saved {
                        println!("saved {}", file.display());
                    } else {
                        eprintln!("couldn’t save {}", file.display());
                    }
                };
                let shell = any
                    .update(cx, |root, _, _| root.downcast::<shell::Shell>().ok())
                    .ok()
                    .flatten()
                    .expect("the shell");
                let git_row = |expanded: bool, cx: &mut gpui::AsyncApp| {
                    shell.update(cx, |shell, cx| shell.fixture_session_git(expanded, cx));
                };
                // The first read fetches: the clone learns it is behind.
                wait(4000).await;
                git_row(false, cx);
                wait(2500).await;
                shot("git-pull", cx);
                git_row(true, cx);
                wait(800).await;
                shot("git-pull-open", cx);

                // A branch of its own, with work not committed yet.
                git(&project, &["switch", "-q", "-c", "fix/admin-copy"]);
                std::fs::write(
                    project.join("README.md"),
                    "# portal\n\nThe admin screens, tidied.\nNew copy for the sign-in page.\n",
                )
                .unwrap();
                std::fs::write(project.join("admin-copy.md"), "Welcome back.\n").unwrap();
                git_row(false, cx);
                wait(5000).await;
                git_row(false, cx);
                wait(2500).await;
                shot("git-commit-push", cx);
                git_row(true, cx);
                wait(800).await;
                shot("git-commit-push-open", cx);

                if capturing {
                    let _ = any.update(cx, |_, window, _| window.remove_window());
                    wait(500).await;
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
