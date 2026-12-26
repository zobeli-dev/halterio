//! Plan Q12 over a real engine and Shell (temp profile, no agent runs,
//! nothing sent):
//!
//! - `HALTERIO_Q12_VIEW=edited` (default): a Cursor chat whose second
//!   message was edited and resent. Cursor can't fork its session, so the
//!   Edited seam says it started over with a summary and carries the
//!   handoff card; the resent message shows its hover actions (Copy, Edit
//!   and resend, Fork from here, Fork into a new worktree).
//! - `HALTERIO_Q12_VIEW=editing`: the same chat with that message open for
//!   editing in the composer ("Editing a message" strip).
//! - `HALTERIO_Q12_VIEW=fork`: a Claude Code fork from a message, resumed
//!   natively (no summary note).
//! - `HALTERIO_Q12_VIEW=read-aloud` (IM31): the edited chat with read aloud
//!   on, the last answer showing its actions (Copy, Read aloud). Needs a
//!   voice on the computer (on Linux espeak-ng or espeak).
//! - `HALTERIO_Q12_VIEW=debug`: the resent message went out in debug mode,
//!   so it shows a "Debug" chip, and it is open for editing again: the
//!   composer has its own words back with debug mode on.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `q12-<view>.png` there and quits (macOS: `render_to_image`). On
//! Linux, run it under Xvfb with a window manager and grab the screen.
//!
//! `cargo run -p halterio-ui --example q12-fork-fixture --features ui-fixture`
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_ui::*;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let view = std::env::var("HALTERIO_Q12_VIEW").unwrap_or_else(|_| "edited".into());
    let temp = tempfile::tempdir()?;
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(&workspace)?;
    let cwd = workspace.to_string_lossy().into_owned();
    let runtime = tokio::runtime::Runtime::new()?;
    let core = runtime.block_on(async {
        halterio_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(halterio_engine::default_registry()),
            halterio_proto::HarnessId::ClaudeCode,
            None,
        )
    })?;
    let harness = if view == "fork" {
        halterio_proto::HarnessId::ClaudeCode
    } else {
        halterio_proto::HarnessId::Cursor
    };
    let config = halterio_proto::ChatConfig {
        harness,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        sandbox: halterio_proto::SandboxLevel::WorkspaceWrite,
        account: None,
    };
    core.workspace.create_chat(
        "main",
        None,
        Some(&core.device_id),
        Some(config.clone()),
        Some(cwd.clone()),
    )?;
    core.workspace
        .rename_chat("main", "Fix the flaky login test")?;
    core.workspace.create_chat_with_parent(
        "kept",
        None,
        Some(&core.device_id),
        Some(config),
        Some(cwd),
        Some("main".into()),
    )?;
    core.workspace
        .rename_chat("kept", "Fix the flaky login test (before edit)")?;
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
    let chats = core.workspace.read_chats()?;
    let device = core.device_id.clone();
    let capture = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);
    let text = |id: &str, text: &str| json!({"id": id, "kind": "text", "text": text});
    let tool = |id: &str, call: serde_json::Value, output: &str| json!({"id": id, "kind": "tool", "call": call, "isError": false, "output": output});
    let first = [
        json!({"id": "u1", "role": "user", "createdAt": 1794200000000_i64, "deviceId": device,
         "parts": [text("t", "The login test fails about one run in five on CI. Find out why.")]}),
        json!({"id": "a1", "role": "assistant", "createdAt": 1794200001000_i64, "deviceId": device, "status": "complete",
        "parts": [
           tool("k1", json!({"kind": "exec", "command": "cargo test -p auth login -- --test-threads=1"}), "test login::signs_in ... FAILED"),
           text("p1", "It's a race: the test asserts before the session cookie is written. Waiting for the cookie fixes it; 50 runs in a row pass."),
        ]}),
    ];
    let seam = if view == "fork" {
        json!({"id": "fork:main", "role": "system", "createdAt": 1794200002000_i64, "deviceId": device, "status": "complete",
         "parts": [{"id": "fork:main", "kind": "fork", "sourceChatId": "kept", "sourceTitle": "Fix the flaky login test",
                    "seam": {"kind": "at", "messageId": "u1", "resume": "native", "harness": "claude-code"}}]})
    } else {
        json!({"id": "edit:kept", "role": "system", "createdAt": 1794200002000_i64, "deviceId": device, "status": "complete",
        "parts": [
           {"id": "edit:kept", "kind": "fork", "sourceChatId": "kept", "sourceTitle": "Fix the flaky login test (before edit)",
            "seam": {"kind": "edited", "messageId": "u2", "resume": "summary", "harness": "cursor"}},
           {"id": "handoff:edit:kept", "kind": "handoff", "from": "Cursor", "to": "Cursor",
            "fromHarness": "cursor", "toHarness": "cursor",
            "brief": {
               "goal": "The login test fails about one run in five on CI. Find out why.",
               "files": ["crates/auth/tests/login.rs"],
               "openQuestions": []
            }}
        ]})
    };
    let edited = "Fix it by waiting for the cookie, and do the same in the logout test.";
    let sent = if view == "debug" {
        halterio_proto::debug_mode::wrap(edited)
    } else {
        edited.to_string()
    };
    let rest = [
        json!({"id": "u2", "role": "user", "createdAt": 1794200003000_i64, "deviceId": device,
         "parts": [text("t", &sent)]}),
        json!({"id": "a2", "role": "assistant", "createdAt": 1794200004000_i64, "deviceId": device, "status": "complete",
        "parts": [
           tool("k2", json!({"kind": "editFile", "path": "crates/auth/tests/login.rs"}), ""),
           tool("k3", json!({"kind": "editFile", "path": "crates/auth/tests/logout.rs"}), ""),
           text("p1", "Both tests now wait for the session cookie before asserting."),
        ]}),
    ];
    let entries: Vec<serde_json::Value> = first
        .into_iter()
        .chain(std::iter::once(seam))
        .chain(rest)
        .collect();

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let mut settings = settings::UiSettings::default();
            settings.read_aloud.enabled = view == "read-aloud";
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
                s.chats = chats;
                s.selected_chat = Some("main".into());
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s.no_project = true;
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(1100.), px(900.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            state.update(cx, |_, cx| cx.notify());
            cx.activate(true);
            let shell = window;
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(800))
                    .await;
                state.update(cx, |s, cx| {
                    s.receive_transcript_frame(
                        halterio_doc::TranscriptFrame::Reset {
                            reset: serde_json::from_value(serde_json::Value::Array(entries))
                                .unwrap(),
                        },
                        cx,
                    )
                    .unwrap();
                    cx.notify();
                });
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let (hover, edit) = match view.as_str() {
                    "editing" => ("u2", Some(edited)),
                    "debug" => ("u2", Some(sent.as_str())),
                    "fork" => ("u2", None),
                    "read-aloud" => ("a2", None),
                    _ => ("u2", None),
                };
                let _ = shell.update(cx, |shell, _, cx| shell.fixture_q12(hover, edit, cx));
                if let Some(dir) = capture {
                    cx.background_executor()
                        .timer(Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let file = dir.join(format!("q12-{view}.png"));
                    let window: gpui::AnyWindowHandle = shell.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(&file).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
