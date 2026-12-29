//! Cloud sandboxes: the sandbox line above the composer
//! (docs/design/cloud-sandboxes.md §10.7). `--state` picks the record:
//! `creating`, `starting`, `syncing`, `running` (default; a run and two
//! background runs), `ready`, `stopped`, `error`, `held` (ready, with
//! changes that weren't applied and the host's reason), `safety` (held for
//! safety), `deleted` (quiet, the host's words), `waiting` (running, under a
//! "Waiting on" line, with held changes: everything stacked), `several` (three
//! sandboxes, two running, one with held changes), `many` (43, most only
//! counted by the record). `--width <px>` narrows the
//! window. `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture
//! <dir>` saves `sandbox-line-<state>.png` there and quits. No engine runs.
//!
//! `cargo run -p halterio-ui --example sandbox-line-fixture --features sandbox-line-fixture`
use chrono::{TimeDelta, Utc};
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry, WaitingReport};
use halterio_proto::cloud_sandbox::{
    ChangedFile, FileChange, HeldPatch, SandboxRunSummary, SessionSandbox, SessionSandboxState,
};
use halterio_proto::{Session, SessionStatus};
use halterio_ui::*;

const CHAT: &str = "fixture-chat";
const DEVICE: &str = "dev-laptop";

struct Fixture {
    composer: Entity<composer::Composer>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .flex()
            .flex_col()
            .justify_end()
            .child(self.composer.clone())
    }
}

fn entry(id: &str, role: MessageRole, text: &str) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: "t0".into(),
            text: text.into(),
        }],
        created_at: (Utc::now() - TimeDelta::minutes(5)).timestamp_millis(),
        device_id: DEVICE.into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

fn record(name: &str) -> SessionSandbox {
    let now = Utc::now().timestamp_millis();
    let run = SandboxRunSummary {
        id: "r-1a2b3c4d".into(),
        command: "cargo test --workspace --all-features -- --test-threads=4".into(),
        started_at: now - 4 * 60_000 - 12_000,
        cores: Some(8),
        ..Default::default()
    };
    let state = match name {
        "creating" => SessionSandboxState::Creating,
        "starting" => SessionSandboxState::Starting,
        "syncing" => SessionSandboxState::Syncing,
        "ready" | "held" | "safety" => SessionSandboxState::Idle,
        "stopped" => SessionSandboxState::Stopped,
        "error" => SessionSandboxState::Error,
        "deleted" => SessionSandboxState::Deleted,
        _ => SessionSandboxState::Running,
    };
    let running = state == SessionSandboxState::Running;
    SessionSandbox {
        session_id: CHAT.into(),
        sandbox_id: Some("sb-5b0f".into()),
        host_device_id: DEVICE.into(),
        state,
        message: match name {
            "syncing" => Some("Sending the session’s files (38 MB)".into()),
            "error" => {
                Some("Agents may run 4 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, on the Cloud page of Settings.".into())
            }
            "deleted" => Some(
                "The sandbox was deleted (on another device, at your cloud provider, or after it had been stopped for long). The next run makes a new one."
                    .into(),
            ),
            _ => None,
        },
        machine: Some("large".into()),
        cores: Some(8),
        memory_gb: Some(16.0),
        run: running.then_some(run),
        // The held run, with the host's reason.
        runs: match name {
            "held" | "waiting" | "safety" => vec![SandboxRunSummary {
                id: "r-77aa66bb".into(),
                command: "make build".into(),
                started_at: now - 60_000,
                ended_at: Some(now - 30_000),
                exit_code: Some(0),
                changed_files: 3,
                patch: Some(halterio_proto::cloud_sandbox::PatchOutcome::Held),
                held_reason: Some(if name == "safety" {
                    "Held for safety: dist/link is a symbolic link. Nothing was applied.".into()
                } else {
                    "The folder changed while it ran.".into()
                }),
                held_for_safety: name == "safety",
                ..Default::default()
            }],
            _ => Vec::new(),
        },
        live_runs: if running { 2 } else { 0 },
        seconds: 5400.0,
        held_patch: matches!(name, "held" | "waiting" | "safety").then(|| HeldPatch {
            more_files: 0,
            run_id: "r-77aa66bb".into(),
            files: ["dist/app.js", "dist/app.css", "logo.png"]
                .into_iter()
                .map(|path| ChangedFile {
                    path: path.into(),
                    change: FileChange::Modified,
                    binary: path.ends_with(".png"),
                })
                .collect(),
            at: now,
        }),
        updated_at: now,
        ..Default::default()
    }
}

/// `several`: the session's first sandbox running, "tests-2" running too,
/// "arm" ready with changes held.
fn several() -> SessionSandbox {
    let mut first = record("running");
    first.live_runs = 0;
    let mut tests = record("running");
    tests.name = Some("tests-2".into());
    tests.sandbox_id = Some("sb-77c1".into());
    tests.live_runs = 0;
    let mut arm = record("held");
    arm.name = Some("arm".into());
    arm.sandbox_id = Some("sb-9e02".into());
    first.others = vec![tests, arm];
    first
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
    let name = argument("--state").unwrap_or_else(|| "running".into());
    let width: f32 = argument("--width")
        .and_then(|w| w.parse().ok())
        .unwrap_or(820.0);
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
            history::init(
                settings.git_history_columns,
                settings.git_history_column_widths,
                settings.git_history_column_order,
                settings.git_history_author_display,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            app_menus::init(cx);
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.local_device_id = Some(DEVICE.into());
                state.chats = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": CHAT, "deviceId": DEVICE, "title": "Fix the build",
                        "archived": false, "createdAt": Utc::now() - TimeDelta::hours(1),
                    }))
                    .unwrap(),
                ];
                state.selected_chat = Some(CHAT.into());
                let now = Utc::now();
                state.sessions = vec![Session {
                    last_turn_outcome: None,
                    terminal_activity: None,
                    last_completed_turn: None,
                    chat_id: CHAT.into(),
                    device_id: DEVICE.into(),
                    status: SessionStatus::Working,
                    started_at: Some(now - TimeDelta::minutes(6)),
                    updated_at: now,
                    running_subagents: 0,
                    open_dialogs: Vec::new(),
                }];
                let mut transcript = vec![
                    entry("u1", MessageRole::User, "Run the whole test suite"),
                    entry(
                        "a1",
                        MessageRole::Assistant,
                        "Running it in the sandbox: it needs more memory than this computer has free.",
                    ),
                ];
                if name == "waiting" {
                    let report = WaitingReport::validate(
                        "CI on PR #314",
                        false,
                        Some("https://github.com/zobeli-dev/halterio/pull/314/checks"),
                    )
                    .unwrap();
                    transcript.push(report.entry("w1", now.timestamp_millis(), DEVICE));
                }
                state.transcript = transcript;
                state.transcript_replayed = true;
                state.sidebar_preferences.cloud_sandboxes = vec![match name.as_str() {
                    "several" => several(),
                    "many" => SessionSandbox {
                        more_sandboxes: 40,
                        more_at_work: 6,
                        ..several()
                    },
                    name => record(name),
                }];
                state
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(width), px(300.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let composer = cx.new(|cx| composer::Composer::new(state, cx));
                        cx.new(|_| Fixture { composer })
                    },
                )
                .expect("open the sandbox line fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let light = if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                    "-light"
                } else {
                    ""
                };
                let file = dir.join(format!("sandbox-line-{name}{light}.png"));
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
