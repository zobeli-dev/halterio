//! Plan Q10's two screens over a real engine and Shell (temp profile, no
//! agent runs, nothing sent):
//!
//! - `HALTERIO_IMPORT_VIEW=picker` (default): the Import a CLI session
//!   dialog. The engine reads Claude Code, Codex and opencode stores laid out
//!   in the temp folder, seeded with the sessions the real CLIs recorded
//!   (`crates/engine/tests/fixtures/session_import/`) plus a few more; one is
//!   already imported, so its row says Open.
//! - `HALTERIO_IMPORT_VIEW=handoff`: a chat that moved from Claude Code to
//!   Codex, with the switch marker and its handoff card.
//!
//! The handoff card starts folded to one line; `HALTERIO_HANDOFF_OPEN=1`
//! unfolds it (as a click on its header would) and adds `-open` to the
//! capture's name.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `import-<view>.png` there and quits (macOS: `render_to_image`). On
//! Linux, run it under Xvfb and grab the screen.
//!
//! `cargo run -p halterio-ui --example import-sessions-fixture --features ui-fixture`
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_ui::*;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

const RECORDED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../engine/tests/fixtures/session_import"
);

/// Write `text` at `path` and date it `ago` back.
fn write_aged(path: &Path, text: &str, ago: Duration) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - ago).unwrap();
}

/// A minimal Claude Code session: one request, one reply.
fn claude_session(id: &str, cwd: &str, branch: &str, request: &str) -> String {
    [
        json!({"type": "user", "message": {"role": "user", "content": request}, "uuid": "u1",
               "cwd": cwd, "sessionId": id, "gitBranch": branch, "timestamp": "2026-11-09T09:00:00Z"}),
        json!({"type": "assistant", "message": {"role": "assistant", "model": "claude-sonnet-4-5",
               "content": [{"type": "text", "text": "On it."}]}, "uuid": "a1",
               "cwd": cwd, "sessionId": id, "timestamp": "2026-11-09T09:00:05Z"}),
    ]
    .iter()
    .map(|l| format!("{l}\n"))
    .collect()
}

/// A minimal Codex rollout.
fn codex_rollout(id: &str, cwd: &str, request: &str) -> String {
    [
        json!({"timestamp": "2026-11-09T08:00:00Z", "type": "session_meta",
               "payload": {"id": id, "cwd": cwd, "originator": "codex_cli_rs", "git": {"branch": "main"}}}),
        json!({"timestamp": "2026-11-09T08:00:01Z", "type": "response_item",
               "payload": {"type": "message", "role": "user",
                           "content": [{"type": "input_text", "text": "<environment_context>\n</environment_context>"}]}}),
        json!({"timestamp": "2026-11-09T08:00:02Z", "type": "response_item",
               "payload": {"type": "message", "role": "user",
                           "content": [{"type": "input_text", "text": request}]}}),
    ]
    .iter()
    .map(|l| format!("{l}\n"))
    .collect()
}

fn stores(root: &Path) -> halterio_engine::session_import::Stores {
    let read = |name: &str| std::fs::read_to_string(format!("{RECORDED}/{name}")).unwrap();
    let hour = Duration::from_secs(3600);
    let claude = root.join("claude");
    let projects = claude.join("projects");
    // The recorded sessions ran in /home/user/rec/*.
    write_aged(
        &projects.join("-home-user-rec-proj/5eec66ef-3321-4ba8-bbf8-ee99d739e97e.jsonl"),
        &read("claude-2.1.319.jsonl"),
        hour * 26,
    );
    for (id, title, branch, ago) in [
        (
            "6a1d2c3e-0000-4000-8000-000000000001",
            "Fix the flaky login test on CI",
            "fix/login-flake",
            Duration::from_secs(600),
        ),
        (
            "6a1d2c3e-0000-4000-8000-000000000002",
            "Add rate limiting to the public API",
            "main",
            hour * 5,
        ),
        (
            "6a1d2c3e-0000-4000-8000-000000000003",
            "Why does the build take 9 minutes now?",
            "main",
            hour * 30,
        ),
    ] {
        write_aged(
            &projects.join(format!("-Users-me-code-acme-api/{id}.jsonl")),
            &claude_session(id, "/Users/me/code/acme-api", branch, title),
            ago,
        );
    }
    let codex = root.join("codex");
    write_aged(
        &codex.join("sessions/2026/11/09/rollout-2026-11-09T11-57-11-01a1c02b-6259-7ad1-8c8e-ec2f50c0a8ed.jsonl"),
        &read("codex-0.167.0.jsonl"),
        hour * 25,
    );
    write_aged(
        &codex.join("sessions/2026/11/09/rollout-2026-11-09T08-00-00-0199aa00-1111-7222-8333-444455556666.jsonl"),
        &codex_rollout(
            "0199aa00-1111-7222-8333-444455556666",
            "/Users/me/code/acme-api",
            "Port the billing webhooks to the new queue",
        ),
        hour * 2,
    );
    let db = root.join("opencode.db");
    halterio_engine::session_import::opencode::create_from_dump(&db, &read("opencode-1.19.5.sql"))
        .unwrap();
    halterio_engine::session_import::Stores {
        claude: vec![claude],
        codex: vec![codex],
        opencode: vec![db],
    }
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let view = std::env::var("HALTERIO_IMPORT_VIEW").unwrap_or_else(|_| "picker".into());
    let temp = tempfile::tempdir()?;
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(&workspace)?;
    let cwd = workspace.to_string_lossy().into_owned();
    halterio_engine::session_import::set_stores(Some(stores(&temp.path().join("stores"))));
    let runtime = tokio::runtime::Runtime::new()?;
    let core = runtime.block_on(async {
        halterio_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(halterio_engine::default_registry()),
            halterio_proto::HarnessId::ClaudeCode,
            None,
        )
    })?;
    // One session is already a chat: its row says Open. (Opening its doc
    // needs the runtime.)
    let enter = runtime.enter();
    let stores = halterio_engine::session_import::stores();
    let loaded = halterio_engine::session_import::load(
        &stores,
        halterio_proto::HarnessId::ClaudeCode,
        "6a1d2c3e-0000-4000-8000-000000000002",
        &core.device_id,
    )
    .map_err(anyhow::Error::msg)?;
    halterio_engine::session_import::import(
        halterio_engine::session_import::ImportTarget {
            workspace: &core.workspace,
            doc_host: &core.doc_host,
        },
        "imported-api",
        None,
        loaded,
    )?;
    drop(enter);
    core.workspace
        .create_chat("handoff", None, Some(&core.device_id), None, Some(cwd))?;
    core.workspace
        .rename_chat("handoff", "Fix the flaky login test")?;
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
    let entries = json!([
        {"id": "u1", "role": "user", "createdAt": 1794200000000_i64, "deviceId": device,
         "parts": [text("t", "The login test fails about one run in five on CI. Find out why and fix it.")]},
        {"id": "a1", "role": "assistant", "createdAt": 1794200001000_i64, "deviceId": device, "status": "complete",
         "parts": [
            tool("k1", json!({"kind": "exec", "command": "cargo test -p auth login -- --test-threads=1"}), "test login::signs_in ... FAILED"),
            tool("k2", json!({"kind": "editFile", "path": "crates/auth/tests/login.rs"}), ""),
            tool("k3", json!({"kind": "editFile", "path": "crates/auth/src/session.rs"}), ""),
            text("p1", "The test asserted before the session cookie was written; it now waits for the cookie. 50 runs in a row pass.\n\nShould I also fix the same wait in the logout test?"),
         ]},
        {"id": "switch:1", "role": "system", "createdAt": 1794200002000_i64, "deviceId": device, "status": "complete",
         "parts": [
            {"id": "switch:1", "kind": "switch", "from": "Claude Code", "to": "Codex",
             "fromHarness": "claude-code", "toHarness": "codex"},
            {"id": "handoff:switch:1", "kind": "handoff", "from": "Claude Code", "to": "Codex",
             "fromHarness": "claude-code", "toHarness": "codex",
             "brief": {
                "goal": "The login test fails about one run in five on CI. Find out why and fix it.",
                "summary": "The flake was a race: the test asserted before the session cookie was written. The test now waits for the cookie and passes 50 runs in a row. Nothing is committed yet. The logout test has the same missing wait but hasn't failed.",
                "summaryBy": "claude-code",
                "files": ["crates/auth/tests/login.rs", "crates/auth/src/session.rs"],
                "diffStat": " crates/auth/src/session.rs  |  6 ++++--\n crates/auth/tests/login.rs | 11 +++++++----\n 2 files changed, 13 insertions(+), 4 deletions(-)",
                "lastDiff": "@@ -40,3 +40,5 @@\n+    wait_for_cookie(&client).await;",
                "openQuestions": ["Should I also fix the same wait in the logout test?"]
             }}
         ]},
        {"id": "u2", "role": "user", "createdAt": 1794200003000_i64, "deviceId": device,
         "parts": [text("t", "Yes, fix the logout test too, then commit.")]},
        {"id": "a2", "role": "assistant", "createdAt": 1794200004000_i64, "deviceId": device, "status": "complete",
         "parts": [
            tool("k4", json!({"kind": "editFile", "path": "crates/auth/tests/logout.rs"}), ""),
            text("p1", "Added the same wait to the logout test and committed both fixes as `fix(auth): wait for the session cookie in login and logout tests`."),
         ]},
    ]);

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
                s.selected_chat = Some("handoff".into());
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
                            reset: serde_json::from_value(entries).unwrap(),
                        },
                        cx,
                    )
                    .unwrap();
                    cx.notify();
                });
                if view == "picker" {
                    let _ = shell.update(cx, |shell, _, cx| shell.fixture_open_import_sessions(cx));
                }
                let handoff_open = std::env::var_os("HALTERIO_HANDOFF_OPEN").is_some();
                if handoff_open {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    let _ = shell.update(cx, |shell, _, cx| {
                        shell
                            .fixture_transcript()
                            .update(cx, |t, cx| t.fixture_handoff_open(true, cx));
                    });
                }
                if let Some(dir) = capture {
                    cx.background_executor()
                        .timer(Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let open = if handoff_open { "-open" } else { "" };
                    let file = dir.join(format!("import-{view}{open}.png"));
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
