//! Cloud sandboxes: the Sandbox surface of a session's side pane
//! (docs/design/cloud-sandboxes.md §10.7), at a side pane's width.
//! `--state` picks it: `running` (default: a live run's output followed,
//! two background servers, a public port), `ended` (ready: a failed run's
//! output open and scrolled up, held changes, ports), `held-failed` (the
//! held changes no longer apply), `offline` (the host is offline: the
//! record's last word), `error` (it couldn't run; the host refused the
//! list), `delete` (Delete's confirmation), `first` (the first-time
//! explanation), `safety` (changes held for safety: Drop only, the host's
//! reason), `stopped` (asleep: its old links aren't shown), `deleted` (the
//! sandbox is gone: no actions, its runs still listed), `several` (the
//! session's first of three sandboxes, with the switcher at the top),
//! `several-b` (the same, "tests-2" selected), `several-many` (43, most only
//! counted by the record). `--width <px>` sets the pane's width (default 460).
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `sandbox-pane-<state>.png` there and quits. No engine runs.
//!
//! `cargo run -p halterio-ui --example sandbox-pane-fixture --features sandbox-pane-fixture`
use chrono::{TimeDelta, Utc};
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_proto::cloud_sandbox::{
    ChangedFile, FileChange, HeldPatch, PatchOutcome, SandboxPort, SandboxRun, SessionSandbox,
    SessionSandboxState,
};
use halterio_ui::*;

const CHAT: &str = "fixture-chat";
const DEVICE: &str = "dev-laptop";
const HOST: &str = "dev-cc-1";

struct Fixture {
    panel: Entity<cloud_sandbox::panel::SandboxPanel>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(self.panel.clone())
    }
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

fn run(
    id: &str,
    command: &str,
    minutes_ago: i64,
    seconds: i64,
    exit: Option<i32>,
    live: bool,
) -> SandboxRun {
    let now = Utc::now().timestamp_millis();
    let started = now - minutes_ago * 60_000;
    SandboxRun {
        id: id.into(),
        command: command.into(),
        started_at: started,
        ended_at: (!live).then_some(started + seconds * 1000),
        exit_code: exit,
        duration_ms: (!live).then_some(seconds as u64 * 1000),
        output_bytes: 48_211,
        cores: Some(8),
        ..Default::default()
    }
}

fn cargo_output(lines: usize, fail: bool) -> String {
    let mut out = String::new();
    for i in 0..lines {
        out.push_str(&format!(
            "\u{1b}[1;32m   Compiling\u{1b}[0m halterio-crate-{i} v0.10.0 (/work/halterio/crates/crate-{i})\n"
        ));
    }
    out.push_str("\u{1b}[1;32m    Finished\u{1b}[0m `test` profile [unoptimized + debuginfo] target(s) in 3m 41s\n");
    out.push_str(
        "     Running unittests src/lib.rs (target/debug/deps/halterio_engine-1f2e3d4c)\n\n",
    );
    out.push_str("running 412 tests\n");
    for i in 0..30 {
        out.push_str(&format!("test cloud_sandbox::tests::case_{i:02} ... ok\n"));
    }
    if fail {
        out.push_str(
            "test cloud_sandbox::tests::a_held_patch_applies ... \u{1b}[31mFAILED\u{1b}[0m\n\n",
        );
        out.push_str("failures:\n\n---- cloud_sandbox::tests::a_held_patch_applies stdout ----\n");
        out.push_str("thread 'cloud_sandbox::tests::a_held_patch_applies' panicked at crates/engine/src/cloud_sandbox/tests.rs:412:9:\n");
        out.push_str("assertion `left == right` failed\n  left: Held\n right: Applied\n\n");
        out.push_str("test result: FAILED. 411 passed; 1 failed; 0 ignored; 0 measured\n");
    } else {
        out.push_str("test cloud_sandbox::tests::a_held_patch_applies ... ");
    }
    out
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
        .unwrap_or(460.0);
    let capture = argument("--capture").map(std::path::PathBuf::from);
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let mut settings = settings::UiSettings::default();
            settings.cloud_sandbox_explained = name != "first";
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
            let now = Utc::now();
            let several = name.starts_with("several");
            let running = name == "running" || several;
            let mut runs = vec![
                run("r-1a2b3c4d", "cargo test --workspace", 4, 0, None, true),
                SandboxRun {
                    background: true,
                    ..run("r-0f9e8d7c", "npm run dev -- --port 3000", 30, 0, None, true)
                },
                SandboxRun {
                    background: true,
                    ..run("r-5e5e5e5e", "python -m http.server 8080", 31, 0, None, true)
                },
                SandboxRun {
                    changed_files: vec![
                        ChangedFile {
                            path: "dist/app.js".into(),
                            change: FileChange::Modified,
                            binary: false,
                        },
                        ChangedFile {
                            path: "logo.png".into(),
                            change: FileChange::Added,
                            binary: true,
                        },
                    ],
                    patch: Some(PatchOutcome::Applied),
                    cores: Some(4),
                    executables: vec!["scripts/release.sh".into()],
                    stopped_leftovers: true,
                    ..run("r-77aa66bb", "make build", 42, 90, Some(0), false)
                },
                SandboxRun {
                    timed_out: true,
                    ..run("r-99cc88dd", "cargo bench --bench engine", 70, 600, None, false)
                },
                SandboxRun {
                    stopped: true,
                    background: true,
                    patch: Some(PatchOutcome::Skipped),
                    ..run("r-12345678", "npm run storybook", 95, 1800, None, false)
                },
            ];
            if !running {
                // Nothing runs now; the test run failed.
                runs.retain(|r| r.id != "r-0f9e8d7c" && r.id != "r-5e5e5e5e");
                runs[0] = SandboxRun {
                    changed_files: vec![ChangedFile {
                        path: "crates/engine/src/cloud_sandbox/tests.rs".into(),
                        change: FileChange::Modified,
                        binary: false,
                    }],
                    patch: Some(PatchOutcome::Held),
                    held_reason: Some(if name == "safety" {
                        "Held for safety: crates/engine/tests/snapshots is a symbolic link. Nothing was applied.".into()
                    } else {
                        "The folder changed while it ran.".into()
                    }),
                    held_for_safety: name == "safety",
                    ..run("r-1a2b3c4d", "cargo test --workspace", 6, 221, Some(101), false)
                };
            }
            let record = SessionSandbox {
                session_id: CHAT.into(),
                sandbox_id: Some("sb-5b0f".into()),
                host_device_id: HOST.into(),
                state: match name.as_str() {
                    "running" | "several" | "several-b" | "several-many" => SessionSandboxState::Running,
                    "offline" => SessionSandboxState::Running,
                    "error" => SessionSandboxState::Error,
                    "stopped" => SessionSandboxState::Stopped,
                    "deleted" => SessionSandboxState::Deleted,
                    _ => SessionSandboxState::Idle,
                },
                message: match name.as_str() {
                    "error" => Some("Agents may run 4 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, on the Cloud page of Settings.".into()),
                    "deleted" => Some("The sandbox was deleted (on another device, at your cloud provider, or after it had been stopped for long). The next run makes a new one.".into()),
                    _ => None,
                },
                machine: Some("large".into()),
                cores: Some(8),
                memory_gb: Some(16.0),
                run: runs.first().map(SandboxRun::summary),
                runs: runs.iter().map(SandboxRun::summary).collect(),
                live_runs: if running { 2 } else { 0 },
                ports: if name == "error" {
                    Vec::new()
                } else {
                    vec![
                        SandboxPort {
                            port: 3000,
                            url: "https://sb-5b0f-3000.on.boat.dev".into(),
                        },
                        SandboxPort {
                            port: 8080,
                            url: "https://sb-5b0f-8080.on.boat.dev".into(),
                        },
                    ]
                },
                seconds: 5400.0,
                // A stopped or deleted record that still lists its links (an
                // older host) shows none.
                held_patch: matches!(name.as_str(), "ended" | "held-failed" | "safety").then(|| HeldPatch {
                    more_files: 0,
                    run_id: "r-1a2b3c4d".into(),
                    files: vec![
                        ChangedFile {
                            path: "crates/engine/src/cloud_sandbox/tests.rs".into(),
                            change: FileChange::Modified,
                            binary: false,
                        },
                        ChangedFile {
                            path: "crates/engine/tests/snapshots/run.snap".into(),
                            change: FileChange::Added,
                            binary: false,
                        },
                        ChangedFile {
                            path: "Cargo.lock".into(),
                            change: FileChange::Modified,
                            binary: false,
                        },
                    ],
                    at: now.timestamp_millis(),
                }),
                updated_at: now.timestamp_millis(),
                name: None,
                others: Vec::new(),
                more_sandboxes: 0,
                more_at_work: 0,
            };
            // `several`: the agent split its tests across two more sandboxes,
            // one running a shard, one stopped after its build.
            let mut record = record;
            if several {
                let tests = SessionSandbox {
                    name: Some("tests-2".into()),
                    sandbox_id: Some("sb-77c1".into()),
                    state: SessionSandboxState::Running,
                    held_patch: None,
                    ports: Vec::new(),
                    live_runs: 0,
                    ..record.clone()
                };
                let arm = SessionSandbox {
                    name: Some("arm".into()),
                    sandbox_id: Some("sb-9e02".into()),
                    state: SessionSandboxState::Stopped,
                    run: None,
                    runs: Vec::new(),
                    live_runs: 0,
                    held_patch: None,
                    ports: Vec::new(),
                    cores: Some(4),
                    memory_gb: Some(8.0),
                    ..record.clone()
                };
                record.others = vec![tests, arm];
                if name == "several-many" {
                    record.more_sandboxes = 40;
                    record.more_at_work = 6;
                }
            }
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.local_device_id = Some(DEVICE.into());
                state.devices = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": HOST, "name": "Cloud computer", "platform": "linux",
                        "lastSeenAt": if name == "offline" { now - TimeDelta::hours(3) } else { now },
                    }))
                    .unwrap(),
                ];
                state.chats = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": CHAT, "deviceId": HOST, "title": "Fix the build",
                        "archived": false, "createdAt": now - TimeDelta::hours(1),
                    }))
                    .unwrap(),
                ];
                state.selected_chat = Some(CHAT.into());
                state.sidebar_preferences.cloud_sandboxes = vec![record];
                state
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(width), px(900.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let panel = cx.new(|cx| {
                            let mut panel =
                                cloud_sandbox::panel::SandboxPanel::new(state, CHAT.into(), cx);
                            if name == "several-b" {
                                panel.select(Some("tests-2".into()), cx);
                            }
                            match name.as_str() {
                                "offline" => {}
                                "error" => panel.fixture_failed(
                                    "Couldn’t read the sandbox’s runs: the computer refused.",
                                    cx,
                                ),
                                _ => panel.fixture_runs(
                                    cloud_sandbox::panel::RunsReply {
                                        sandbox: None,
                                        hours_used: Some(1.5),
                                        runs: runs.clone(),
                                    },
                                    cx,
                                ),
                            }
                            match name.as_str() {
                                "running" | "several" | "several-b" | "several-many" => panel.fixture_output(
                                    "r-1a2b3c4d",
                                    &cargo_output(400, false),
                                    true,
                                    None,
                                    false,
                                    cx,
                                ),
                                "ended" | "held-failed" | "safety" => panel.fixture_output(
                                    "r-1a2b3c4d",
                                    &cargo_output(120, true),
                                    false,
                                    Some(4_000_000),
                                    true,
                                    cx,
                                ),
                                _ => {}
                            }
                            if name == "held-failed" {
                                panel.fixture_patch_error(
                                    "Couldn’t apply the changes: crates/engine/src/cloud_sandbox/tests.rs changed since. Drop them, or ask the agent to run again.",
                                    cx,
                                );
                            }
                            panel.fixture_flags(name == "first", name == "delete", cx);
                            panel
                        });
                        cx.new(|_| Fixture { panel })
                    },
                )
                .expect("open the sandbox pane fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let light = if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                    "-light"
                } else {
                    ""
                };
                let file = dir.join(format!("sandbox-pane-{name}{light}.png"));
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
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
