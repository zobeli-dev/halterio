//! A session's programs (DAN-113): the production Shell over a real
//! in-process engine and a temp profile, with one session whose agent
//! started programs with `terminal_run`.
//!
//! Static mode (default) injects the session's programs and its transcript
//! rows; nothing runs. `--scene` picks what shows:
//! - `drawer` (default): the drawer open on "backend" (running, Stop and
//!   "Started by the agent" at the strip's right end), with "portal admin
//!   :4200" (running), "migrate" (exit 0) and one of the person's own
//!   shells;
//! - `one`: the drawer closed, one program running: the line above the
//!   composer and the toggle's dot;
//! - `several`: the drawer closed, three running;
//! - `failed`: the drawer closed, one failed and not looked at;
//! - `ended`: the drawer open on "migrate" (its last line: "Ended · exit
//!   code 0 · 12 s");
//! - `stopped`: the drawer open on "worker" ("Stopped · 4 min");
//! - `failed-tab`: the drawer open on the failed program's tab.
//!
//! `--live` instead calls the engine's real `RunChatProgram` for the
//! session (a few lines, then a wait), so the tab comes from
//! `WatchChatPrograms` by itself; it captures `live-running`, presses Stop
//! and captures `live-stopped`. An engine without the method prints the
//! error and exits non-zero.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `programs-<scene>-<dark|light>.png` there (outside the checkout)
//! and quits.
//!
//! `cargo run -p halterio-ui --example chat-programs-fixture --features ui-fixture -- --scene one`
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{TimeDelta, Utc};
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry, TranscriptFrame};
use halterio_proto::{ChatProgram, ChatProgramState, ToolCall};
use halterio_ui::*;
use serde_json::json;

const CHAT: &str = "programs";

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

fn text(id: &str, text: &str) -> MessagePart {
    MessagePart::Text {
        id: id.into(),
        text: text.into(),
    }
}

fn tool(id: &str, name: &str, input: serde_json::Value, is_error: bool) -> MessagePart {
    MessagePart::Tool {
        id: id.into(),
        call: ToolCall::Mcp {
            server: "halterio".into(),
            tool: name.into(),
            input: Some(input),
        },
        is_error,
        resolved: true,
        output: None,
        diff: None,
        output_ref: None,
        output_bytes: None,
        diff_ref: None,
        diff_stats: None,
        subagent_ref: None,
        subagent_status: None,
        subagent_tail: None,
    }
}

/// The conversation: the person asks, the agent starts two programs,
/// reads one's output, and answers.
fn transcript(device: &str, at: i64) -> Vec<SessionMessageEntry> {
    let entry = |id: &str, role, parts, created_at| SessionMessageEntry {
        id: String::from(id),
        role,
        parts,
        created_at,
        device_id: device.into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    };
    vec![
        entry(
            "u1",
            MessageRole::User,
            vec![text(
                "t0",
                "Start the backend stack and the admin app so we can test the screens against them.",
            )],
            at - 20_000,
        ),
        entry(
            "a1",
            MessageRole::Assistant,
            vec![
                text(
                    "t1",
                    "Docker Desktop is running now. I’ll start the backend stack and the admin app so I can test the screens against them.",
                ),
                tool(
                    "p1",
                    "terminal_run",
                    json!({"command": "docker compose up", "name": "backend"}),
                    false,
                ),
                tool(
                    "p2",
                    "terminal_run",
                    json!({"command": "pnpm start --port 4200", "name": "portal admin :4200", "cwd": "apps/admin"}),
                    false,
                ),
                tool(
                    "p3",
                    "terminal_output",
                    json!({"terminal": "portal admin :4200"}),
                    false,
                ),
                tool("p4", "terminal_list", json!({}), false),
                text(
                    "t2",
                    "Both are up: the API gateway answers on :8080 and the admin app compiled on :4200.",
                ),
            ],
            at,
        ),
    ]
}

/// What `docker compose up` printed.
fn compose_log() -> String {
    let mut out = String::from("\x1b[90m$\x1b[0m docker compose up\r\n[+] up 18/19\r\n");
    for (name, state, secs) in [
        ("backend-postgres-1", "Healthy", "9.7s"),
        ("backend-keycloak-1", "Started", "4.7s"),
        ("backend-rabbitmq-1", "Healthy", "14.9s"),
        ("backend-portal.api-1", "Started", "10.8s"),
        ("backend-portal.apigateway-1", "Started", "14.1s"),
    ] {
        out.push_str(&format!(
            " \x1b[32m\u{2714}\x1b[0m Container {name:<34} \x1b[32m{state:<10}\x1b[0m {secs:>6}\r\n"
        ));
    }
    out.push_str(" \x1b[33m-\x1b[0m Container backend-rabbitmq-init-1       Waiting     35.8s\r\n");
    out.push_str("portal.apigateway-1  | info: listening on http://0.0.0.0:8080\r\n");
    out
}

fn admin_log() -> String {
    "\x1b[90m>\x1b[0m portal-admin@2.4.0 start\r\n\x1b[90m>\x1b[0m ng serve --port 4200\r\n\r\n\x1b[32m\u{2714}\x1b[0m Browser application bundle generation complete.\r\n\r\n** Angular Live Development Server is listening on localhost:4200 **\r\n".into()
}

fn migrate_log() -> String {
    "\x1b[90m$\x1b[0m pnpm db:migrate\r\nApplying 20261214_add_portal_roles … done\r\nApplying 20261214_seed_admin … done\r\n2 migrations applied.\r\n".into()
}

fn failing_log() -> String {
    "\x1b[90m>\x1b[0m ng serve --port 4200\r\n\x1b[31mError:\x1b[0m Port 4200 is already in use.\r\nUse '--port' to specify a different port.\r\n".into()
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let scene = argument("--scene").unwrap_or_else(|| "drawer".into());
    let live = std::env::args().any(|arg| arg == "--live");
    let light = std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some();
    let capture = argument("--capture").map(std::path::PathBuf::from);
    if let Some(dir) = &capture {
        std::fs::create_dir_all(dir)?;
        let dir = dir.canonicalize()?;
        let repository = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()?;
        anyhow::ensure!(
            !dir.starts_with(&repository),
            "Captures must stay outside the repository"
        );
    }
    let temp = tempfile::tempdir()?;
    let runtime = tokio::runtime::Runtime::new()?;
    let core = Arc::new(runtime.block_on(async {
        halterio_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(halterio_engine::default_registry()),
            halterio_proto::HarnessId::ClaudeCode,
            None,
        )
    })?);
    let project = temp.path().join("portal");
    std::fs::create_dir_all(project.join("apps/admin"))?;
    let project_path = project.to_string_lossy().into_owned();
    core.workspace.create_space(
        "portal",
        &core.device_id,
        &project_path,
        Some("portal".into()),
        false,
    )?;
    // Full access and a folder: the host starts programs only for a session
    // it knows isn't held to a sandbox (`--live`).
    core.workspace.create_chat(
        CHAT,
        Some("portal"),
        Some(&core.device_id),
        Some(halterio_proto::ChatConfig {
            harness: halterio_proto::HarnessId::ClaudeCode,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            sandbox: halterio_proto::SandboxLevel::DangerFullAccess,
            account: None,
        }),
        Some(project_path.clone()),
    )?;
    core.workspace.rename_chat(CHAT, "Test the admin screens")?;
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
    let failure: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let result = failure.clone();

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let mut settings = settings::UiSettings::default();
            settings.sidebar_width = 260.0;
            settings.session_info_hidden = true;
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
                    serde_json::from_value(json!({"id": device, "name": "This device",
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
                            size(px(1200.), px(820.)),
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
            let device = render_core.device_id.clone();
            let project_path = project_path.clone();
            cx.spawn(async move |cx| {
                let executor = cx.background_executor().clone();
                let wait = |ms: u64| executor.timer(Duration::from_millis(ms));
                let any: gpui::AnyWindowHandle = window.into();
                let shot = |name: String, cx: &mut gpui::AsyncApp| {
                    let Some(dir) = capture.clone() else {
                        return;
                    };
                    let file = dir.join(format!("programs-{name}-{tone}.png"));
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
                wait(2000).await;
                let now = Utc::now();
                let at = (now - TimeDelta::minutes(5)).timestamp_millis();
                let show_transcript = |cx: &mut gpui::AsyncApp| {
                    let entries = transcript(&device, at);
                    state.update(cx, |state, cx| {
                        state
                            .receive_transcript_frame(TranscriptFrame::Reset { reset: entries }, cx)
                            .unwrap();
                        cx.notify();
                    });
                };
                show_transcript(cx);
                if live {
                    let outcome = run_live(&state, any, CHAT, cx).await;
                    match outcome {
                        Ok(()) => {
                            wait(2500).await;
                            shot("live-running".into(), cx);
                            let terminal = state.read_with(cx, |state, _| {
                                state
                                    .chat_programs
                                    .programs(CHAT)
                                    .iter()
                                    .find(|p| p.is_running())
                                    .map(|p| p.terminal_id.clone())
                            });
                            if let Some(terminal) = terminal {
                                // The tab the watch adopted, with what the
                                // real program printed.
                                let shell = any
                                    .update(cx, |root, _, _| root.downcast::<shell::Shell>().ok())
                                    .ok()
                                    .flatten()
                                    .expect("the shell");
                                let shown = terminal.clone();
                                shell.update(cx, |shell, cx| {
                                    shell.fixture_show_program(CHAT, &shown, cx)
                                });
                                wait(2500).await;
                                shot("live-tab".into(), cx);
                                cx.update(|cx| {
                                    chat_programs::stop_program(&state, CHAT, &terminal, cx)
                                });
                                wait(3500).await;
                                shot("live-stopped".into(), cx);
                            } else {
                                *result.lock().unwrap() =
                                    Some("No running program arrived from WatchChatPrograms".into());
                            }
                        }
                        Err(error) => {
                            *result.lock().unwrap() = Some(format!("RunChatProgram failed: {error}"));
                        }
                    }
                } else {
                    let minute = 60_000u64;
                    let now_ms = now.timestamp_millis() as u64;
                    let program = |id: &str, name: &str, command: &str, cwd: &str, ago: u64| {
                        ChatProgram {
                            terminal_id: id.into(),
                            chat_id: CHAT.into(),
                            name: name.into(),
                            command: command.into(),
                            cwd: cwd.into(),
                            shell: "powershell.exe".into(),
                            state: ChatProgramState::Running,
                            exit_code: None,
                            started_at: now_ms - ago,
                            ended_at: None,
                        }
                    };
                    let admin_cwd = format!("{project_path}/apps/admin");
                    let backend = program(
                        "term-backend",
                        "backend",
                        "docker compose up",
                        &project_path,
                        4 * minute,
                    );
                    let admin = program(
                        "term-admin",
                        "portal admin :4200",
                        "pnpm start --port 4200",
                        &admin_cwd,
                        4 * minute - 20_000,
                    );
                    let migrate = ChatProgram {
                        state: ChatProgramState::Exited,
                        exit_code: Some(0),
                        ended_at: Some(now_ms - 3 * minute - 48_000),
                        ..program(
                            "term-migrate",
                            "migrate",
                            "pnpm db:migrate",
                            &project_path,
                            4 * minute,
                        )
                    };
                    let worker = program(
                        "term-worker",
                        "worker",
                        "pnpm --filter worker dev --watch --inspect=9229 --env-file ../../.env.development.local",
                        &project_path,
                        3 * minute,
                    );
                    let stopped_worker = ChatProgram {
                        state: ChatProgramState::Stopped,
                        ended_at: Some(now_ms - 10_000),
                        started_at: now_ms - 4 * minute - 10_000,
                        ..worker.clone()
                    };
                    let failed_admin = ChatProgram {
                        state: ChatProgramState::Exited,
                        exit_code: Some(1),
                        ended_at: Some(now_ms - 20_000),
                        ..admin.clone()
                    };
                    // Tabs with what they printed (no engine stream).
                    let shell = any
                        .update(cx, |root, _, _| root.downcast::<shell::Shell>().ok())
                        .ok()
                        .flatten()
                        .expect("the shell");
                    let panel = shell.update(cx, |shell, cx| shell.fixture_terminal_panel(cx));
                    let (programs, logs, own_tab, later, show): (
                        Vec<ChatProgram>,
                        Vec<String>,
                        bool,
                        Option<Vec<ChatProgram>>,
                        Option<&str>,
                    ) = match scene.as_str() {
                        "one" => (vec![backend.clone()], vec![compose_log()], false, None, None),
                        "several" => (
                            vec![backend.clone(), admin.clone(), worker.clone()],
                            vec![compose_log(), admin_log(), String::new()],
                            false,
                            None,
                            None,
                        ),
                        "failed" | "failed-tab" => (
                            vec![backend.clone(), admin.clone()],
                            vec![compose_log(), failing_log()],
                            false,
                            // It fails while the app watches: not looked at.
                            Some(vec![backend.clone(), failed_admin.clone()]),
                            (scene == "failed-tab").then_some("term-admin"),
                        ),
                        "ended" => (
                            vec![backend.clone(), admin.clone(), migrate.clone()],
                            vec![compose_log(), admin_log(), migrate_log()],
                            true,
                            None,
                            Some("term-migrate"),
                        ),
                        "stopped" => (
                            vec![backend.clone(), stopped_worker.clone()],
                            vec![compose_log(), "\x1b[90m$\x1b[0m pnpm --filter worker dev --watch\r\nworker | watching for changes…\r\nworker | job queue drained (0 pending)\r\n".into()],
                            false,
                            None,
                            Some("term-worker"),
                        ),
                        _ => (
                            vec![backend.clone(), admin.clone(), migrate.clone()],
                            vec![compose_log(), admin_log(), migrate_log()],
                            true,
                            None,
                            Some("term-backend"),
                        ),
                    };
                    panel.update(cx, |panel, cx| {
                        for (program, log) in programs.iter().zip(&logs) {
                            panel.fixture_program_tab(program, log.as_bytes(), cx);
                        }
                        if own_tab {
                            panel.fixture_terminal(
                                CHAT,
                                "PowerShell",
                                b"PS C:\\work\\portal> git status --short\r\n M apps/admin/src/app/roles.ts\r\nPS C:\\work\\portal> ",
                                cx,
                            );
                        }
                    });
                    shell.update(cx, |shell, cx| {
                        shell.fixture_chat_programs(CHAT, programs.clone(), cx);
                        if let Some(later) = later.clone() {
                            shell.fixture_chat_programs(CHAT, later, cx);
                        }
                    });
                    if let Some(later) = &later {
                        // The streams of programs that ended since end too.
                        panel.update(cx, |panel, cx| {
                            for program in later.iter().filter(|p| !p.is_running()) {
                                panel.fixture_program_exit(
                                    CHAT,
                                    &program.terminal_id,
                                    program.exit_code,
                                    cx,
                                );
                            }
                        });
                    }
                    if let Some(terminal) = show {
                        shell.update(cx, |shell, cx| {
                            shell.fixture_show_program(CHAT, terminal, cx)
                        });
                    }
                    wait(600).await;
                    // Rows are built off the UI thread: open the groups once in.
                    let transcript = shell.update(cx, |shell, _| shell.fixture_transcript());
                    for _ in 0..30 {
                        if transcript.update(cx, |t, cx| t.fixture_open_tool_groups(cx)) {
                            break;
                        }
                        wait(100).await;
                    }
                    wait(1200).await;
                    shot(scene.clone(), cx);
                }
                // gpui ends the process when the app quits, so a failed live
                // run leaves here, non-zero, instead of after `run`.
                if let Some(error) = result.lock().unwrap().take() {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
                if capturing {
                    let _ = any.update(cx, |_, window, _| window.remove_window());
                    wait(500).await;
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    if let Some(error) = failure.lock().unwrap().take() {
        anyhow::bail!(error);
    }
    Ok(())
}

/// `--live`: the engine's own `RunChatProgram` for the session; then wait
/// for `WatchChatPrograms` to bring the program in.
async fn run_live(
    state: &gpui::Entity<state::AppState>,
    _window: gpui::AnyWindowHandle,
    chat: &str,
    cx: &mut gpui::AsyncApp,
) -> anyhow::Result<()> {
    let engine = state
        .read_with(cx, |state, _| state.engine().cloned())
        .ok_or_else(|| anyhow::anyhow!("no engine"))?;
    let command = if cfg!(windows) {
        "1..5 | ForEach-Object { \"line $_ from the fixture\" }; Start-Sleep -Seconds 600"
    } else {
        "for i in 1 2 3 4 5; do printf 'line %s from the fixture\\n' $i; done; sleep 600"
    };
    let program = engine
        .client()
        .call(
            halterio_rpc::methods::RUN_CHAT_PROGRAM,
            json!({ "chatId": chat, "command": command, "name": "fixture" }),
        )
        .await
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    println!("RunChatProgram: {program}");
    for _ in 0..50 {
        let arrived = state.read_with(cx, |state, _| state.chat_programs.any_running(chat));
        if arrived {
            return Ok(());
        }
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
    }
    anyhow::bail!("RunChatProgram answered, but WatchChatPrograms brought nothing in 10 s")
}
