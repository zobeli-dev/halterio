//! A side chat's transcript with the result cards its `report_result` calls
//! leave (Phase 7, O5): done with every artifact, blocked, and failed, under
//! the parent's routing headers. A real engine and Shell over a temp profile;
//! the transcript arrives as a reset frame. No agent runs and nothing is sent.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `side-result.png` there and quits.
//!
//! `cargo run -p halterio-ui --example side-result-fixture --features ui-fixture`
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_ui::*;
use serde_json::json;
use std::sync::Arc;

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

const PARENT: &str = "0f3a91c2-lead";

fn header(text: &str) -> String {
    format!(
        "[Message from Halterio chat Release lead (0f3a91c2), your parent. Before your final reply, call the Halterio `report_result` tool with your status, a summary and your branch and files: that is what your parent reads. To ask it something, use `send_message`, chat {PARENT}.]\n\n{text}"
    )
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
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
    core.workspace
        .create_chat("side-result", None, Some(&core.device_id), None, Some(cwd))?;
    core.workspace
        .rename_chat("side-result", "Fix flaky login test")?;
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
    let exec = |id: &str, command: &str, output: &str| {
        json!({"id": id, "kind": "tool", "call": {"kind": "exec", "command": command},
               "isError": false, "output": output})
    };
    let entries = json!([
        {"id": "u1", "role": "user", "createdAt": 1788900000000_i64, "deviceId": device,
         "parts": [text("t", &header("Bump the auth crate's MSRV to 1.86."))]},
        {"id": "a1", "role": "assistant", "createdAt": 1788900001000_i64, "deviceId": device, "status": "complete",
         "parts": [text("p1", "I need a decision before I change it.")]},
        {"id": "result:1", "role": "system", "createdAt": 1788900002000_i64, "deviceId": device, "status": "complete",
         "parts": [{"id": "result:1", "kind": "result", "status": "blocked",
            "summary": "The workspace pins one MSRV for every crate. Raising it for auth alone means splitting the setting, or raising it everywhere: which do you want?"}]},
        {"id": "u2", "role": "user", "createdAt": 1788900003000_i64, "deviceId": device,
         "parts": [text("t", &header("Raise it everywhere, and push the branch."))]},
        {"id": "a2", "role": "assistant", "createdAt": 1788900004000_i64, "deviceId": device, "status": "complete",
         "parts": [exec("k1", "git push -u origin halterio/fix-login-flake", "fatal: could not read Username for 'https://github.com'"),
                   text("p1", "The push needs credentials this machine doesn't have.")]},
        {"id": "result:2", "role": "system", "createdAt": 1788900005000_i64, "deviceId": device, "status": "complete",
         "parts": [{"id": "result:2", "kind": "result", "status": "failed",
            "summary": "Raised the MSRV to 1.86 everywhere and committed it, but couldn't push: git has no GitHub credentials here.",
            "artifacts": {"branch": "halterio/fix-login-flake", "files": ["Cargo.toml"]}}]},
        {"id": "u3", "role": "user", "createdAt": 1788900006000_i64, "deviceId": device,
         "parts": [text("t", &header("Credentials are set up now. The login test also fails about one run in five on CI: find out why, fix it, and open a pull request."))]},
        {"id": "a3", "role": "assistant", "createdAt": 1788900007000_i64, "deviceId": device, "status": "complete",
         "parts": [
            exec("k2", "cargo test -p auth login -- --test-threads=1", "test login::signs_in ... ok"),
            exec("k3", "gh pr create --fill", "https://github.com/acme/app/pull/482"),
            text("p1", "The test asserted before the session cookie was written. It now waits for it."),
         ]},
        {"id": "result:3", "role": "system", "createdAt": 1788900008000_i64, "deviceId": device, "status": "complete",
         "parts": [{"id": "result:3", "kind": "result", "status": "done",
            "summary": "The login test raced the session cookie write: it asserted before the cookie landed. It now waits for the cookie, and 50 runs in a row pass.",
            "artifacts": {
                "branch": "halterio/fix-login-flake",
                "files": ["crates/auth/tests/login.rs", "crates/auth/src/session.rs", "crates/auth/src/cookie.rs",
                          "crates/auth/src/lib.rs", "crates/auth/Cargo.toml", "docs/auth.md", "CHANGELOG.md", "crates/auth/tests/common/mod.rs"],
                "prUrl": "https://github.com/acme/app/pull/482",
                "notes": "The same wait is missing in the logout test; it hasn't failed yet, so I left it."
            }}]},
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
                s.selected_chat = Some("side-result".into());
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
                            size(px(1100.), px(1300.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            state.update(cx, |_, cx| cx.notify());
            cx.activate(true);
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(800))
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
                if let Some(dir) = capture {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let file = dir.join("side-result.png");
                    let window: gpui::AnyWindowHandle = window.into();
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
