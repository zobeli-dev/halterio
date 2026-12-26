//! IM15 over a real engine and Shell (temp profile, no agent runs, nothing
//! sent): a session's notification level, and the NEW divider.
//!
//! `HALTERIO_IM15_VIEW`:
//! - `menu` (default): a session's menu on its Notifications page, set to
//!   Needs you only.
//! - `side`: a side chat's page while its parent is muted (the note).
//! - `bulk`: the page for three selected sessions.
//! - `hover`: a muted session; rest the pointer on its row (third in the
//!   list) to see its hover card.
//! - `divider`: a session with three turns you haven't seen: it opens at the
//!   divider.
//! - `answer`: one new turn with tool calls: it opens at the final answer.
//! - `long`: a long session (`HALTERIO_IM15_ENTRIES` turns, default 400)
//!   opened with one new turn; prints how long opening took as JSON and
//!   quits. `HALTERIO_IM15_NO_UNREAD=1` opens it with nothing new, the path
//!   every open took before IM15.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `im15-<view>.png` there and quits (macOS: `render_to_image`). On
//! Linux, run it under Xvfb with a window manager and grab the screen.
//!
//! `cargo run -p halterio-ui --example notify-divider-fixture --features ui-fixture`
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_proto::notify_level::{NotifyLevel, SessionNotifyLevel};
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

/// When the person last saw the main session, epoch ms.
const SEEN: i64 = 1_794_200_000_000;

fn text(id: &str, text: &str) -> Value {
    json!({"id": id, "kind": "text", "text": text})
}

fn exec(id: &str, command: &str, output: &str) -> Value {
    json!({"id": id, "kind": "tool", "call": {"kind": "exec", "command": command},
           "isError": false, "output": output})
}

fn user(id: &str, at: i64, device: &str, body: &str) -> Value {
    json!({"id": id, "role": "user", "createdAt": at, "deviceId": device,
           "parts": [text(&format!("{id}-t"), body)]})
}

fn reply(id: &str, at: i64, device: &str, parts: Vec<Value>) -> Value {
    json!({"id": id, "role": "assistant", "createdAt": at, "deviceId": device,
           "status": "complete", "durationMs": 20_000, "parts": parts})
}

const PARAGRAPH: &str = "The login test signs in, then reads the session cookie to check the user it belongs to. On CI the cookie is written by a background task that can finish after the assertion runs, so about one run in five reads an empty jar and fails.";

/// The turns you saw: `count` of them, all before [`SEEN`].
fn history(count: usize, device: &str) -> Vec<Value> {
    let mut entries = Vec::new();
    for turn in 0..count {
        let at = SEEN - 3_600_000 + turn as i64 * 1_000;
        entries.push(user(
            &format!("old-u{turn}"),
            at,
            device,
            "Look at the login test again and tell me what you find.",
        ));
        entries.push(reply(
            &format!("old-a{turn}"),
            at + 100,
            device,
            vec![
                exec(
                    "k",
                    "cargo test -p auth login",
                    "test login::signs_in ... ok",
                ),
                text("p", PARAGRAPH),
            ],
        ));
    }
    entries
}

/// One new turn with tool calls between a short opening and the answer.
fn new_turn(n: usize, device: &str) -> Vec<Value> {
    let at = SEEN + 60_000 + n as i64 * 120_000;
    // An answer taller than the window, so the session opens at its start.
    let long = vec![PARAGRAPH; 10].join("\n\n");
    vec![
        user(
            &format!("new-u{n}"),
            at,
            device,
            "Fix it by waiting for the cookie, and do the same in the logout test.",
        ),
        reply(
            &format!("new-a{n}"),
            at + 1_000,
            device,
            vec![
                text(
                    "p0",
                    "I’ll reproduce it first, then wait for the cookie in both tests.",
                ),
                exec(
                    "k1",
                    "cargo test -p auth login -- --test-threads=1",
                    "test login::signs_in ... FAILED",
                ),
                exec(
                    "k2",
                    "rg -n \"session_cookie\" crates/auth/tests",
                    "crates/auth/tests/login.rs:41\ncrates/auth/tests/logout.rs:28",
                ),
                text(
                    "p1",
                    "Both tests read the cookie straight after signing in. I’ll add a helper that waits for it.",
                ),
                exec(
                    "k5",
                    "cargo clippy -p auth --tests",
                    "Finished `dev` profile",
                ),
                text("p3", PARAGRAPH),
                exec(
                    "k6",
                    "git diff --stat",
                    " crates/auth/tests/login.rs   | 4 +++-\n crates/auth/tests/logout.rs  | 4 +++-\n crates/auth/tests/support.rs | 18 ++++++++++++++++++",
                ),
                exec(
                    "k3",
                    "cargo test -p auth -- --test-threads=1",
                    "test result: ok. 38 passed",
                ),
                exec(
                    "k4",
                    "for i in $(seq 50); do cargo test -q -p auth login || break; done",
                    "50 runs, 0 failures",
                ),
                text(
                    "p2",
                    &format!(
                        "Fixed. `wait_for_session_cookie` polls the jar for up to two seconds, and both tests call it before asserting.\n\n{long}\n\nWith the wait, 50 runs in a row pass locally, and the logout test no longer depends on the same timing. The helper lives in `crates/auth/tests/support.rs`, so the next test that signs in can use it too."
                    ),
                ),
            ],
        ),
    ]
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let view = std::env::var("HALTERIO_IM15_VIEW").unwrap_or_else(|_| "menu".into());
    let long_turns: usize = std::env::var("HALTERIO_IM15_ENTRIES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(400);
    let unread = std::env::var_os("HALTERIO_IM15_NO_UNREAD").is_none();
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
    let config = halterio_proto::ChatConfig {
        harness: halterio_proto::HarnessId::ClaudeCode,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        sandbox: halterio_proto::SandboxLevel::WorkspaceWrite,
        account: None,
    };
    for (id, title, parent) in [
        ("deps", "Bump the HTTP client", None),
        ("docs", "Update the README for 0.7", None),
        ("main", "Fix the flaky login test", None),
        ("side", "Check the logout test", Some("main")),
    ] {
        core.workspace.create_chat_with_parent(
            id,
            None,
            Some(&core.device_id),
            Some(config.clone()),
            Some(cwd.clone()),
            parent.map(str::to_owned),
        )?;
        core.workspace.rename_chat(id, title)?;
    }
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
    let mut chats = core.workspace.read_chats()?;
    for chat in &mut chats {
        // Every session has something you haven't seen, so the sidebar looks
        // like a working day; the main one is the one opened.
        chat.last_seen_at = chrono::DateTime::from_timestamp_millis(SEEN);
        chat.last_message_at = chrono::DateTime::from_timestamp_millis(SEEN + 600_000);
    }
    let capture = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);
    let entries: Vec<Value> = match view.as_str() {
        "divider" => history(3, &device)
            .into_iter()
            .chain((0..3).flat_map(|n| new_turn(n, &device)))
            .collect(),
        "long" => history(long_turns, &device)
            .into_iter()
            .chain(new_turn(0, &device))
            .collect(),
        _ => history(2, &device)
            .into_iter()
            .chain(new_turn(0, &device))
            .collect(),
    };
    let entry_count = entries.len();
    let levels = match view.as_str() {
        "side" | "hover" => vec![SessionNotifyLevel {
            session_id: "main".into(),
            level: NotifyLevel::Muted,
        }],
        "menu" => vec![SessionNotifyLevel {
            session_id: "main".into(),
            level: NotifyLevel::NeedsYou,
        }],
        _ => Vec::new(),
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
                s.sidebar_preferences.notify_levels = levels;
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
                            size(px(1100.), px(860.)),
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
                let opens_unread =
                    matches!(view.as_str(), "divider" | "answer") || (view == "long" && unread);
                let any: gpui::AnyWindowHandle = shell.into();
                let started = Instant::now();
                state.update(cx, |s, cx| {
                    if opens_unread {
                        s.fixture_unread_since("main", SEEN); // IM15-ONLY
                    }
                    s.receive_transcript_frame(
                        halterio_doc::TranscriptFrame::Reset {
                            reset: serde_json::from_value(Value::Array(entries)).unwrap(),
                        },
                        cx,
                    )
                    .unwrap();
                });
                let applied = started.elapsed();
                let _ = any.update(cx, |_, w, cx| w.draw(cx).clear());
                let first_frame = started.elapsed();
                let second = Instant::now();
                let _ = any.update(cx, |_, w, cx| w.draw(cx).clear());
                let second_frame = second.elapsed();
                if view == "long" {
                    cx.background_executor()
                        .timer(Duration::from_millis(300))
                        .await;
                    let _ = any.update(cx, |_, w, cx| w.draw(cx).clear());
                    let (top, divider) = shell
                        .update(cx, |shell, _, cx| {
                            let transcript = shell.fixture_transcript().read(cx);
                            let top = transcript.fixture_top_entry().map(|s| s.to_string()); // IM15-ONLY
                            let divider = transcript.new_divider_entry().map(|s| s.to_string()); // IM15-ONLY
                            (top, divider)
                        })
                        .unwrap_or_default();
                    println!(
                        "{}",
                        json!({
                            "entries": entry_count,
                            "unread": unread,
                            "applyMs": applied.as_secs_f64() * 1000.0,
                            "openMs": first_frame.as_secs_f64() * 1000.0,
                            "secondFrameMs": second_frame.as_secs_f64() * 1000.0,
                            "topEntry": top,
                            "divider": divider,
                        })
                    );
                    cx.update(|cx| cx.quit());
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let _ = shell.update(cx, |shell, _, cx| match view.as_str() {
                    "menu" => shell.fixture_open_notify_level("main".into(), Vec::new(), cx),
                    "side" => shell.fixture_open_notify_level("side".into(), Vec::new(), cx),
                    "bulk" => shell.fixture_open_notify_level(
                        "main".into(),
                        vec!["main".into(), "docs".into(), "deps".into()],
                        cx,
                    ),
                    _ => {}
                });
                if let Some(dir) = capture {
                    cx.background_executor()
                        .timer(Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let file = dir.join(format!("im15-{view}.png"));
                    let _ = any.update(cx, |_, w, cx| {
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
