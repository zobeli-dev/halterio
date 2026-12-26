//! Find in chat (Q7) over a long transcript: 400 turns of prose, code,
//! tables and tool calls, far more than the list ever lays out. A real engine
//! and Shell over a temp profile; the transcript arrives as a reset frame. No
//! agent runs and nothing is sent.
//!
//! The fixture opens the find bar, types the query one key at a time (printing
//! how long each keystroke took, index included), steps back to a match near
//! the top of the chat, then searches for a word that only appears inside a
//! collapsed tool call's output.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `find-in-chat.png` and `find-in-chat-tool.png` there and quits.
//!
//! `cargo run -p halterio-ui --example find-in-chat-fixture --features ui-fixture`
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_ui::*;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

const TURNS: usize = 400;

fn transcript(device: &str) -> Value {
    let text = |id: &str, text: &str| json!({"id": id, "kind": "text", "text": text});
    let exec = |id: &str, command: &str, output: &str| {
        json!({"id": id, "kind": "tool", "call": {"kind": "exec", "command": command},
               "isError": false, "output": output})
    };
    let mut entries = Vec::new();
    for turn in 0..TURNS {
        let at = 1788900000000_i64 + turn as i64 * 60_000;
        entries.push(json!({"id": format!("u{turn}"), "role": "user", "createdAt": at, "deviceId": device,
            "parts": [text("t", &format!("Step {turn}: the login test still fails about one run in five. Can you check the session cookie again?"))]}));
        let output = if turn == 37 {
            "running 12 tests\ntest login::signs_in ... FAILED\n\n---- login::signs_in stdout ----\nthread panicked: cookie jar was empty (ratchet guard not released)".to_string()
        } else {
            format!(
                "running 12 tests\ntest login::signs_in ... ok\ntest result: ok. 12 passed; finished in 0.{turn:02}s"
            )
        };
        entries.push(json!({"id": format!("a{turn}"), "role": "assistant", "createdAt": at + 1000, "deviceId": device,
            "status": "complete",
            "parts": [
                exec("k1", &format!("cargo test -p auth login -- --test-threads=1 # run {turn}"), &output),
                exec("k2", "rg -n \"set_cookie\" crates/auth/src", "crates/auth/src/session.rs:88:    jar.set_cookie(session);"),
                text("p", &format!(
                    "Run {turn} passed. The test asserted before the **session cookie** was written, so it now waits for it:\n\n\
                     ```rust\nlet cookie = jar.wait_for(\"session\", Duration::from_secs(2)).await?;\nassert_eq!(cookie.path(), \"/\");\n```\n\n\
                     | Check | Result |\n| --- | --- |\n| Sign in | ok |\n| Session cookie | written after {} ms |\n\n\
                     The logout test has the same race; I left it alone because it hasn't failed yet.",
                    40 + turn % 17
                )),
            ]}));
    }
    Value::Array(entries)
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
        .create_chat("find-in-chat", None, Some(&core.device_id), None, Some(cwd))?;
    core.workspace
        .rename_chat("find-in-chat", "Fix flaky login test")?;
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
    let entries = transcript(&device);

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
                s.selected_chat = Some("find-in-chat".into());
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
                            size(px(1200.), px(900.)),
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
                let executor = cx.background_executor().clone();
                let wait = |ms: u64| executor.timer(Duration::from_millis(ms));
                wait(800).await;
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
                wait(1500).await;
                let any: gpui::AnyWindowHandle = window.into();
                let transcript = window
                    .update(cx, |shell, _, _| shell.fixture_transcript())
                    .unwrap();
                let rows = transcript.read_with(cx, |t, _| t.fixture_row_count());
                // mod-f, then the query one key at a time.
                let _ = any.update(cx, |_, w, cx| {
                    transcript.update(cx, |t, cx| t.open_find(w, cx));
                });
                wait(300).await;
                let query = "session cookie";
                let mut worst = Duration::ZERO;
                let mut total = Duration::ZERO;
                for end in 1..=query.len() {
                    let started = Instant::now();
                    transcript.update(cx, |t, cx| t.set_find_query(&query[..end], cx));
                    let key = started.elapsed();
                    let started = Instant::now();
                    let _ = any.update(cx, |_, w, cx| {
                        w.refresh();
                        w.draw(cx).clear();
                    });
                    let frame = started.elapsed();
                    worst = worst.max(key + frame);
                    total += key + frame;
                    wait(16).await;
                }
                let (index, search, matches) = transcript.read_with(cx, |t, _| {
                    let bar = t.find_bar().unwrap();
                    (bar.last_index, bar.last_search, bar.results().total)
                });
                println!(
                    "find-in-chat: {rows} rows; first index {index:?}; last search {search:?}; \
                     {} keystrokes, worst {worst:?} (search + frame), mean {:?}; {matches} matches",
                    query.len(),
                    total / query.len() as u32
                );
                // Back to a match near the top of the chat.
                for _ in 0..(matches * 9 / 10) {
                    transcript.update(cx, |t, cx| t.find_step(false, cx));
                }
                wait(1200).await;
                let label = transcript.read_with(cx, |t, _| {
                    let bar = t.find_bar().unwrap();
                    format!(
                        "{:?} of {}",
                        bar.active().map(|ix| ix + 1),
                        bar.results().total
                    )
                });
                println!("find-in-chat: active match {label}");
                let save = |name: &str, cx: &mut gpui::AsyncApp| {
                    if let Some(dir) = &capture {
                        let _ = std::fs::create_dir_all(dir);
                        let file = dir.join(name);
                        let saved = any
                            .update(cx, |_, w, cx| {
                                w.draw(cx).clear();
                                w.render_to_image()
                                    .ok()
                                    .is_some_and(|image| image.save(&file).is_ok())
                            })
                            .unwrap_or(false);
                        // Linux renderers can't read a frame back: grab the
                        // X display instead (ImageMagick, e.g. under Xvfb).
                        if !saved && std::env::var_os("DISPLAY").is_some() {
                            let _ = std::process::Command::new("import")
                                .args(["-window", "root"])
                                .arg(&file)
                                .status();
                        }
                    }
                };
                save("find-in-chat.png", cx);
                // A word only a collapsed tool call's output holds.
                transcript.update(cx, |t, cx| t.set_find_query("ratchet", cx));
                wait(1200).await;
                let tool = transcript.read_with(cx, |t, _| t.find_bar().unwrap().results().total);
                println!("find-in-chat: {tool} match(es) for \"ratchet\"");
                save("find-in-chat-tool.png", cx);
                if capture.is_some() {
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
