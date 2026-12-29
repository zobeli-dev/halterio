//! Cloud sandboxes: the Cloud page (everything that runs in the cloud).
//! `--state` picks it: `busy` (default: 2 Cloud computers, 12 agents, 8
//! sandboxes, two of them this app can't place), `idle` (one Cloud computer,
//! nothing running), `empty` (a provider, no Cloud computer yet), `confirm`
//! (busy, with a sandbox's Delete asking to be confirmed), `maximum` (idle,
//! with the person's own maximum for agents), `warning` (busy, and many
//! machines run), `old-edge` (idle, at an edge with limits of its own).
//! `--width <px>` narrows the window. `HALTERIO_PALETTE_LIGHT` shows the light appearance;
//! `--capture <dir>` saves `cloud-page-<state>.png` there and quits (with
//! `--end`, scrolled to the end: `cloud-page-<state>-end.png`). With
//! `--tall` the window is tall enough for the whole busy page. No engine
//! runs.
//!
//! `cargo run -p halterio-ui --example cloud-page-fixture --features cloud-page-fixture`
use chrono::{TimeDelta, Utc};
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_proto::cloud_sandbox::{
    CloudSandboxList, SandboxRunInfo, SandboxRunSummary, SandboxSize, SandboxView, SessionSandbox,
    SessionSandboxState,
};
use halterio_proto::{CloudComputer, CloudComputers, CloudUse, Session, SessionStatus};
use halterio_ui::*;

const DEVICE: &str = "dev-laptop";

struct Fixture {
    page: Entity<cloud_sandbox::page::CloudOverview>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(self.page.clone())
    }
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

fn size_of(id: &str) -> SandboxSize {
    let (vcpu, memory_gb) = match id {
        "small" => (2, 4.0),
        "large" => (8, 16.0),
        "xlarge" => (16, 32.0),
        _ => (4, 8.0),
    };
    SandboxSize {
        id: id.into(),
        vcpu,
        memory_gb,
        price: None,
    }
}

fn computer(n: u32, state: &str) -> CloudComputer {
    CloudComputer {
        id: format!("cc-{n}"),
        name: if n == 1 {
            "Cloud computer".into()
        } else {
            format!("Cloud computer {n}")
        },
        state: state.into(),
        machine: if n == 1 { "default" } else { "large" }.into(),
        created_at: i64::from(n),
        device_id: Some(format!("dev-cc-{n}")),
        provider: Some("boat".into()),
        connection_id: Some("cx-1".into()),
        ..Default::default()
    }
}

/// Boat for computers, Fly.io Sprites for sandboxes.
fn providers() -> halterio_proto::CloudProviders {
    let provider = |id: &str, name: &str| {
        serde_json::json!({
            "id": id, "name": name, "uses": ["computers", "sandboxes"], "connect": ["key"],
            "about": "", "billingUrl": format!("https://{id}.example/billing"),
        })
    };
    serde_json::from_value(serde_json::json!({
        "providers": [provider("boat", "Boat"), provider("sprites", "Fly.io Sprites")],
        "connections": [
            {"id": "cx-1", "provider": "boat", "status": "connected"},
            {"id": "cx-2", "provider": "sprites", "status": "connected"},
        ],
        "defaults": {"computers": "cx-1", "sandboxes": "cx-2"},
        "available": true,
    }))
    .unwrap()
}

/// (chat, host, title, harness, model, working minutes / waiting / done,
/// sandbox: (id, edge state, size, command running, hours)).
struct Agent {
    chat: &'static str,
    host: &'static str,
    title: &'static str,
    model: &'static str,
    work: Work,
    sandbox: Option<(
        &'static str,
        &'static str,
        &'static str,
        Option<&'static str>,
        f64,
    )>,
}

#[derive(Clone, Copy)]
enum Work {
    Working(i64),
    Waiting,
    Done,
}

fn is_busy(name: &str) -> bool {
    matches!(name, "busy" | "confirm" | "warning")
}

/// How agents use Cloud; `None` at an older edge.
fn agents_use(name: &str, running: u32) -> Option<CloudUse> {
    if name == "old-edge" {
        return None;
    }
    Some(CloudUse {
        max_running: (name == "maximum").then_some(4),
        warn_at: (name == "warning").then_some(8),
        running: Some(running),
        warning: (name == "warning").then(|| {
            format!("{running} machines are running in your Boat and Fly.io Sprites accounts. Each provider bills you for its own.")
        }),
        ..Default::default()
    })
}

fn agents(name: &str) -> Vec<Agent> {
    if !is_busy(name) {
        return Vec::new();
    }
    use Work::*;
    vec![
        Agent {
            chat: "c1",
            host: "dev-cc-1",
            title: "Fix the flaky sync test",
            model: "claude-opus-5-5",
            work: Working(4),
            sandbox: Some((
                "sb-1",
                "ready",
                "large",
                Some("cargo test --workspace -- sync::"),
                1.5,
            )),
        },
        Agent {
            chat: "c2",
            host: "dev-cc-1",
            title: "Port the settings page to the new widgets",
            model: "claude-sonnet-5-5",
            work: Working(12),
            sandbox: None,
        },
        Agent {
            chat: "c3",
            host: "dev-cc-1",
            title: "Upgrade to Rust 1.93",
            model: "gpt-5.3-codex",
            work: Waiting,
            sandbox: Some(("sb-2", "ready", "xlarge", None, 3.2)),
        },
        Agent {
            chat: "c4",
            host: "dev-cc-1",
            title: "Dev server for the landing page",
            model: "claude-sonnet-5-5",
            work: Done,
            sandbox: Some((
                "sb-3",
                "ready",
                "default",
                Some("npm run dev -- --port 3000"),
                0.4,
            )),
        },
        Agent {
            chat: "c5",
            host: "dev-cc-1",
            title: "Write the release notes",
            model: "claude-haiku-5-5",
            work: Working(1),
            sandbox: None,
        },
        Agent {
            chat: "c6",
            host: "dev-cc-1",
            title: "Benchmark the transcript",
            model: "claude-opus-5-5",
            work: Done,
            sandbox: Some(("sb-4", "stopped", "large", None, 6.0)),
        },
        Agent {
            chat: "c7",
            host: "dev-cc-2",
            title: "Android build for 0.11",
            model: "claude-opus-5-5",
            work: Working(31),
            sandbox: Some(("sb-5", "provisioning", "xlarge", None, 0.0)),
        },
        Agent {
            chat: "c8",
            host: "dev-cc-2",
            title: "Triage the crash reports",
            model: "claude-sonnet-5-5",
            work: Waiting,
            sandbox: None,
        },
        Agent {
            chat: "c9",
            host: "dev-cc-2",
            title: "Rewrite the importer",
            model: "gpt-5.3-codex",
            work: Working(7),
            sandbox: None,
        },
        Agent {
            chat: "c10",
            host: "dev-cc-2",
            title: "Docs site search",
            model: "claude-sonnet-5-5",
            work: Done,
            sandbox: Some(("sb-6", "error", "default", None, 0.1)),
        },
        Agent {
            chat: "c11",
            host: DEVICE,
            title: "Profile the cold start",
            model: "claude-opus-5-5",
            work: Working(2),
            sandbox: Some((
                "sb-7",
                "ready",
                "large",
                Some("cargo build --release --timings"),
                0.8,
            )),
        },
        Agent {
            chat: "c12",
            host: DEVICE,
            title: "Tidy the README",
            model: "claude-haiku-5-5",
            work: Done,
            sandbox: None,
        },
    ]
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let name = argument("--state").unwrap_or_else(|| "busy".into());
    let width: f32 = argument("--width")
        .and_then(|w| w.parse().ok())
        .unwrap_or(900.0);
    let tall = std::env::args().any(|arg| arg == "--tall");
    let end = std::env::args().any(|arg| arg == "--end");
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
            composer::init(cx, settings.composer_send_behavior);
            let now = Utc::now();
            let now_ms = now.timestamp_millis();
            let busy = is_busy(&name);
            let agents = agents(&name);
            let mut edge: Vec<SandboxView> = agents
                .iter()
                .filter_map(|agent| {
                    let (id, state, machine, command, hours) = agent.sandbox?;
                    Some(SandboxView {
                        id: id.into(),
                        session_id: agent.chat.into(),
                        session_title: Some(agent.title.into()),
                        host_device_id: agent.host.into(),
                        state: state.into(),
                        machine: machine.into(),
                        size: size_of(machine),
                        provider: Some("sprites".into()),
                        seconds: hours * 3600.0,
                        error: (state == "error").then(|| {
                            "Couldn’t start the sandbox: the provider is busy. Try again in a minute.".into()
                        }),
                        run: command.map(|command| SandboxRunInfo {
                            id: format!("r-{id}"),
                            command: command.into(),
                            started_at: now_ms - 3 * 60_000,
                            ..Default::default()
                        }),
                        ..Default::default()
                    })
                })
                .collect();
            if busy {
                // The flaky-test session split its run across a second
                // sandbox, by name; another session elsewhere did too.
                edge.push(SandboxView {
                    id: "sb-1b".into(),
                    session_id: "c1".into(),
                    session_title: Some("Fix the flaky sync test".into()),
                    name: Some("shard-2".into()),
                    host_device_id: "dev-cc-1".into(),
                    state: "ready".into(),
                    machine: "large".into(),
                    size: size_of("large"),
                    seconds: 0.5 * 3600.0,
                    run: Some(SandboxRunInfo {
                        id: "r-sb-1b".into(),
                        command: "cargo test --workspace -- --partition hash:2/2".into(),
                        started_at: now_ms - 3 * 60_000,
                        ..Default::default()
                    }),
                    ..Default::default()
                });
                edge.push(SandboxView {
                    id: "sb-8b".into(),
                    session_id: "elsewhere-1".into(),
                    session_title: Some("Fix CI".into()),
                    name: Some("arm".into()),
                    host_device_id: "dev-studio".into(),
                    host_name: Some("Studio".into()),
                    state: "ready".into(),
                    machine: "default".into(),
                    size: size_of("default"),
                    seconds: 0.2 * 3600.0,
                    ..Default::default()
                });
                edge.push(SandboxView {
                    id: "sb-8".into(),
                    session_id: "elsewhere-1".into(),
                    session_title: Some("Fix CI".into()),
                    host_device_id: "dev-studio".into(),
                    host_name: Some("Studio".into()),
                    state: "ready".into(),
                    machine: "default".into(),
                    size: size_of("default"),
                    seconds: 2.0 * 3600.0,
                    ..Default::default()
                });
                edge.push(SandboxView {
                    id: "sb-9".into(),
                    session_id: "elsewhere-2".into(),
                    session_title: Some("Nightly e2e".into()),
                    host_device_id: "dev-mini".into(),
                    host_name: Some("Mac mini".into()),
                    state: "stopped".into(),
                    machine: "large".into(),
                    size: size_of("large"),
                    seconds: 9.5 * 3600.0,
                    ..Default::default()
                });
            }
            let running = edge.iter().filter(|v| v.state == "ready").count() as u32;
            // The Cloud computers run too.
            let computers = match name.as_str() {
                "empty" => 0,
                _ if busy => 2,
                _ => 1,
            };
            let set = agents_use(&name, running + computers);
            let list = CloudSandboxList {
                sandboxes: edge.clone(),
                limit: if set.is_some() { 1000 } else { 16 },
                running,
                session_limit: if set.is_some() { 1000 } else { 8 },
                r#use: set.clone(),
                machines: ["small", "default", "large", "xlarge"]
                    .into_iter()
                    .map(size_of)
                    .collect(),
                gpu: false,
                available: true,
            };
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.local_device_id = Some(DEVICE.into());
                state.auth = Some(halterio_proto::AuthState::SignedIn {
                    user: halterio_proto::UserProfile {
                        id: "u".into(),
                        email: "fixture@example.com".into(),
                        name: None,
                    },
                    org_id: Some("org".into()),
                });
                state.cloud_status = Some(halterio_proto::CloudStatus {
                    state: halterio_proto::CloudState::Ready,
                    available: true,
                    provider: Some(halterio_proto::CloudProviderState::Connected),
                    ..Default::default()
                });
                state.cloud_use = set.clone();
                let computers: Vec<CloudComputer> =
                    (1..=computers).map(|n| computer(n, "ready")).collect();
                state.set_cloud_computers(&CloudComputers {
                    computers,
                    limit: 1000,
                    r#use: set.clone(),
                    available: true,
                    ..Default::default()
                });
                state.devices = ["dev-cc-1", "dev-cc-2", DEVICE]
                    .into_iter()
                    .map(|id| {
                        serde_json::from_value(serde_json::json!({
                            "id": id, "name": id, "platform": "linux", "lastSeenAt": now,
                        }))
                        .unwrap()
                    })
                    .collect();
                state.chats = agents
                    .iter()
                    .enumerate()
                    .map(|(ix, agent)| {
                        serde_json::from_value(serde_json::json!({
                            "id": agent.chat, "deviceId": agent.host, "title": agent.title,
                            "archived": false,
                            "createdAt": now - TimeDelta::hours(2),
                            "lastMessageAt": now - TimeDelta::minutes(ix as i64 * 7 + 1),
                            "config": {
                                "harness": if agent.model.starts_with("gpt") { "codex" } else { "claude-code" },
                                "model": agent.model, "reasoning": null, "sandbox": "workspace-write",
                            },
                        }))
                        .unwrap()
                    })
                    .collect();
                state.sessions = agents
                    .iter()
                    .filter_map(|agent| {
                        let (status, started) = match agent.work {
                            Work::Working(minutes) => {
                                (SessionStatus::Working, Some(now - TimeDelta::minutes(minutes)))
                            }
                            Work::Waiting => (SessionStatus::AwaitingInput, None),
                            Work::Done => return None,
                        };
                        Some(Session {
                            last_turn_outcome: None,
                            terminal_activity: None,
                            last_completed_turn: None,
                            chat_id: agent.chat.into(),
                            device_id: agent.host.into(),
                            status,
                            started_at: started,
                            updated_at: now,
                            running_subagents: 0,
                            open_dialogs: Vec::new(),
                        })
                    })
                    .collect();
                state.sidebar_preferences.cloud_sandboxes = agents
                    .iter()
                    .filter_map(|agent| {
                        let (id, edge_state, machine, command, hours) = agent.sandbox?;
                        let size = size_of(machine);
                        let state = match (edge_state, command) {
                            (_, Some(_)) => SessionSandboxState::Running,
                            (s, None) => SessionSandboxState::from_edge(s),
                        };
                        // c1's second sandbox, "shard-2", rides along.
                        let others = if agent.chat == "c1" && busy {
                            vec![SessionSandbox {
                                session_id: agent.chat.into(),
                                name: Some("shard-2".into()),
                                sandbox_id: Some("sb-1b".into()),
                                host_device_id: agent.host.into(),
                                state: SessionSandboxState::Running,
                                machine: Some(machine.into()),
                                cores: Some(size.vcpu),
                                memory_gb: Some(size.memory_gb),
                                run: Some(SandboxRunSummary {
                                    id: "r-sb-1b".into(),
                                    command: "cargo test --workspace -- --partition hash:2/2"
                                        .into(),
                                    started_at: now_ms - 3 * 60_000,
                                    ..Default::default()
                                }),
                                seconds: 0.5 * 3600.0,
                                updated_at: now_ms,
                                ..Default::default()
                            }]
                        } else {
                            Vec::new()
                        };
                        Some(SessionSandbox {
                            others,
                            session_id: agent.chat.into(),
                            sandbox_id: Some(id.into()),
                            host_device_id: agent.host.into(),
                            state,
                            machine: Some(machine.into()),
                            cores: Some(size.vcpu),
                            memory_gb: Some(size.memory_gb),
                            run: command.map(|command| SandboxRunSummary {
                                id: format!("r-{id}"),
                                command: command.into(),
                                started_at: now_ms - 3 * 60_000,
                                ..Default::default()
                            }),
                            seconds: hours * 3600.0,
                            updated_at: now_ms,
                            ..Default::default()
                        })
                    })
                    .collect();
                state
            });
            state.update(cx, |state, cx| state.set_cloud_providers(providers(), cx));
            let height = if tall { 1900.0 } else { 900.0 };
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(width), px(height)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let page = cx.new(|cx| {
                            let mut page = cloud_sandbox::page::CloudOverview::new(state, cx);
                            page.fixture(list, now_ms, cx);
                            // What the model picker learned from the live
                            // catalogs (Opus 5.5 is also in Claude's
                            // curated list, so it needs none).
                            page.fixture_model_labels(
                                &[
                                    ("claude-sonnet-5-5", "Sonnet 5.5"),
                                    ("claude-haiku-5-5", "Haiku 5.5"),
                                    ("gpt-5.3-codex", "GPT-5.3-Codex"),
                                ],
                                cx,
                            );
                            if name == "confirm" {
                                page.fixture_confirm("sb-4", cx);
                            }
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the Cloud page fixture");
            if capture.is_none() {
                cx.activate(true);
            }
            if let Some(dir) = capture.clone() {
                let light = if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                    "-light"
                } else {
                    ""
                };
                let file = dir.join(format!(
                    "cloud-page-{name}{}{light}.png",
                    if end { "-end" } else { "" }
                ));
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let handle = window;
                    let window: gpui::AnyWindowHandle = window.into();
                    if end {
                        let _ = window.update(cx, |_, w, cx| w.draw(cx).clear());
                        let _ = handle.update(cx, |fixture, _, cx| {
                            fixture
                                .page
                                .update(cx, |page, cx| page.fixture_scroll_end(cx))
                        });
                    }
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
