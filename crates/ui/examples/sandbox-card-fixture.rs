//! Cloud sandboxes: the transcript's `sandbox_run` command card
//! (docs/design/cloud-sandboxes.md §10.6). One reply with seven runs:
//! running, passed (with changes applied and a file made executable),
//! failed (its changes held, with the host's reason), timed out, stopped,
//! one whose changes weren't brought back (a Read only session), and one
//! that couldn't run; then the other sandbox tools' chips. Every group and
//! card is open, with the runs' output read. `--closed` leaves the cards shut
//! (the groups open).
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `sandbox-card.png` there and quits. No engine runs.
//!
//! `cargo run -p halterio-ui --example sandbox-card-fixture --features sandbox-card-fixture`
use chrono::{TimeDelta, Utc};
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use halterio_proto::ToolCall;
use halterio_proto::cloud_sandbox::{
    PatchOutcome, SandboxRunSummary, SessionSandbox, SessionSandboxState,
};
use halterio_ui::*;

const CHAT: &str = "fixture-chat";
const DEVICE: &str = "dev-laptop";

struct Fixture {
    transcript: Entity<transcript::Transcript>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(self.transcript.clone())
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

fn text(id: &str, text: &str) -> MessagePart {
    MessagePart::Text {
        id: id.into(),
        text: text.into(),
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let closed = std::env::args().any(|arg| arg == "--closed");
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
            history::init(
                settings.git_history_columns,
                settings.git_history_column_widths,
                settings.git_history_column_order,
                settings.git_history_author_display,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            app_menus::init(cx);
            let now = Utc::now();
            let at = (now - TimeDelta::minutes(20)).timestamp_millis();
            let run = |id: &str, command: &str, offset_s: i64| SandboxRunSummary {
                id: id.into(),
                command: command.into(),
                started_at: at + offset_s * 1000,
                cores: Some(8),
                ..Default::default()
            };
            let read_only = "This session is Read only, so the run’s changes stayed in the sandbox; nothing in the folder changed.";
            let runs = vec![
                // Newest first, as the record keeps them.
                SandboxRunSummary {
                    ended_at: Some(at + 655_000),
                    exit_code: Some(0),
                    duration_ms: Some(4_000),
                    patch: Some(PatchOutcome::Skipped),
                    held_reason: Some(read_only.into()),
                    ..run("r-7", "cargo fmt --all", 650)
                },
                run("r-6", "cargo test --workspace", 600),
                SandboxRunSummary {
                    ended_at: Some(at + 540_000),
                    stopped: true,
                    background: true,
                    duration_ms: Some(240_000),
                    patch: Some(PatchOutcome::Skipped),
                    ..run("r-5", "npm run dev -- --port 3000", 300)
                },
                SandboxRunSummary {
                    ended_at: Some(at + 300_000),
                    timed_out: true,
                    duration_ms: Some(120_000),
                    ..run("r-4", "cargo bench --bench engine", 180)
                },
                SandboxRunSummary {
                    ended_at: Some(at + 175_000),
                    exit_code: Some(101),
                    duration_ms: Some(52_000),
                    changed_files: 1,
                    patch: Some(PatchOutcome::Held),
                    held_reason: Some("The folder changed while it ran.".into()),
                    ..run("r-3", "cargo test -p halterio-engine cloud_sandbox", 120)
                },
                SandboxRunSummary {
                    ended_at: Some(at + 110_000),
                    exit_code: Some(0),
                    duration_ms: Some(90_000),
                    changed_files: 2,
                    patch: Some(PatchOutcome::Applied),
                    cores: Some(4),
                    ..run("r-2", "make build", 10)
                },
            ];
            let entries = vec![
                SessionMessageEntry {
                    id: "u1".into(),
                    role: MessageRole::User,
                    parts: vec![text("t0", "Build it and run the tests in a sandbox")],
                    created_at: at - 5_000,
                    device_id: DEVICE.into(),
                    status: Some(MessageStatus::Complete),
                    continuation_of: None,
                    duration_ms: None,
                },
                SessionMessageEntry {
                    id: "a1".into(),
                    role: MessageRole::Assistant,
                    parts: vec![
                        text("t1", "I’ll build first, then run the tests on a bigger machine."),
                        tool("p1", "sandbox_run", serde_json::json!({"command": "make build"}), false),
                        tool("p2", "sandbox_run", serde_json::json!({"command": "cargo test -p halterio-engine cloud_sandbox", "cwd": "crates/engine"}), false),
                        tool("p3", "sandbox_run", serde_json::json!({"command": "cargo bench --bench engine", "needs": {"cores": 8}}), true),
                        tool("p4", "sandbox_run", serde_json::json!({"command": "npm run dev -- --port 3000", "background": true}), false),
                        tool("p5", "sandbox_expose", serde_json::json!({"port": 3000}), false),
                        tool("p6", "sandbox_stop_run", serde_json::json!({"run": "r-5"}), false),
                        tool("p7", "sandbox_run", serde_json::json!({"command": "nvidia-smi && python train.py", "needs": {"gpu": true}}), true),
                        tool("p8", "sandbox_run", serde_json::json!({"command": "cargo test --workspace"}), false),
                        tool("p9", "sandbox_status", serde_json::json!({}), false),
                        tool("p10", "sandbox_run", serde_json::json!({"command": "cargo fmt --all"}), false),
                    ],
                    created_at: at,
                    device_id: DEVICE.into(),
                    status: Some(MessageStatus::Streaming),
                    continuation_of: None,
                    duration_ms: None,
                },
            ];
            let record = SessionSandbox {
                session_id: CHAT.into(),
                sandbox_id: Some("sb-5b0f".into()),
                host_device_id: DEVICE.into(),
                state: SessionSandboxState::Running,
                cores: Some(8),
                memory_gb: Some(16.0),
                run: runs.first().cloned(),
                runs,
                seconds: 5400.0,
                updated_at: now.timestamp_millis(),
                ..Default::default()
            };
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.local_device_id = Some(DEVICE.into());
                state.chats = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": CHAT, "deviceId": DEVICE, "title": "Fix the build",
                        "archived": false, "createdAt": now - TimeDelta::hours(1),
                    }))
                    .unwrap(),
                ];
                state.sidebar_preferences.cloud_sandboxes = vec![record];
                state
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(1100.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let transcript = cx.new(|cx| transcript::Transcript::new(state, cx));
                        transcript.update(cx, |t, cx| {
                            t.fixture_sandbox_conversation(CHAT, entries, cx)
                        });
                        cx.new(|_| Fixture { transcript })
                    },
                )
                .expect("open the sandbox card fixture");
            cx.activate(true);
            let capturing = capture.is_some();
            let output = |fail: bool| {
                let mut out = String::new();
                for i in 0..40 {
                    out.push_str(&format!("test cloud_sandbox::tests::case_{i:02} ... ok\n"));
                }
                if fail {
                    out.push_str("test cloud_sandbox::tests::a_held_patch_applies ... FAILED\n\nfailures:\n    cloud_sandbox::tests::a_held_patch_applies\n\ntest result: FAILED. 40 passed; 1 failed\n");
                } else {
                    out.push_str("test cloud_sandbox::tests::sync_is_warm ... ");
                }
                out
            };
            let outputs = vec![
                (
                    "r-2".to_string(),
                    "   Compiling halterio v0.10.0\n    Finished release in 1m 28s\nwrote dist/app.js\nwrote logo.png\n".to_string(),
                    vec!["Made executable: scripts/release.sh".to_string()],
                ),
                (
                    "r-3".to_string(),
                    output(true),
                    vec!["The folder changed while it ran.".to_string()],
                ),
                ("r-6".to_string(), output(false), Vec::new()),
                (
                    "r-7".to_string(),
                    "Diff in crates/engine/src/lib.rs at line 12\n".to_string(),
                    vec![read_only.to_string()],
                ),
            ];
            cx.spawn(async move |cx| {
                // Rows are built off the UI thread: open them once they're in.
                for _ in 0..40 {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(100))
                        .await;
                    let window: gpui::AnyWindowHandle = window.into();
                    let opened = window
                        .update(cx, |root, _, cx| {
                            let fixture = root.downcast::<Fixture>().ok()?;
                            let transcript = fixture.read(cx).transcript.clone();
                            Some(transcript.update(cx, |t, cx| {
                                t.fixture_sandbox_open(outputs.clone(), !closed, cx)
                            }))
                        })
                        .ok()
                        .flatten()
                        .unwrap_or(false);
                    if opened {
                        break;
                    }
                }
                if let Some(dir) = capture {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1200))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let light = if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                        "-light"
                    } else {
                        ""
                    };
                    let file = dir.join(format!(
                        "sandbox-card{}{light}.png",
                        if closed { "-closed" } else { "" }
                    ));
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
            if !capturing {
                cx.on_window_closed(|cx, _| cx.quit()).detach();
            }
        });
    Ok(())
}
