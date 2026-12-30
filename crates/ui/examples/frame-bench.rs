//! Offscreen frame-cost benchmark: the real shell with native CoreText and a
//! headless Metal renderer, real animation clocks, no window server and no
//! focus to lose. Usage: `frame-bench FRAMES_JSON OUTPUT_JSON`, where
//! FRAMES_JSON comes from `PERF_CAPTURE_ONLY=1 node scripts/perf-bench.mjs`.
//!
//! Scenarios, each reporting main-thread CPU per drawn frame and how often the
//! sidebar and transcript re-rendered:
//!   stream  the reply replayed at its recorded cadence while the session is
//!           Working (so its sidebar row shows the spinner)
//!   scroll  wheel scrolling up and down the finished transcript
//!   hover   the pointer sweeping the sidebar rows
//!   working an agent runs and nothing else changes; working-background is
//!           the same with another window in front (DAN-151)
//!   idle    nothing happening
//! FRAME_BENCH_SESSIONS sets how many sessions the sidebar lists (default 25,
//! like perf-bench; the performance budget's sidebar check uses 300).
//! The loop ticks every 8 ms, like a 120 Hz display. Main-thread CPU comes
//! from the thread CPU clock, so a busy machine skews it less than wall time.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_ui::*;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(serde::Deserialize)]
struct Frame {
    at: u64,
    frame: halterio_doc::TranscriptFrame,
}

#[cfg(not(target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("This benchmark requires macOS")
}

#[cfg(target_os = "macos")]
fn thread_cpu() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a valid out-pointer for the duration of the call.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

#[derive(Default)]
struct Scenario {
    started: Option<Instant>,
    ticks: u64,
    cpu: Duration,
    frame_costs: Vec<f64>,
    sidebar: u64,
    transcript: u64,
    notifies: u64,
    states: u64,
}

impl Scenario {
    fn report(&mut self) -> serde_json::Value {
        let seconds = self.started.map_or(0.0, |t| t.elapsed().as_secs_f64());
        let frames = self.frame_costs.len();
        self.frame_costs.sort_by(f64::total_cmp);
        let at = |p: f64| {
            self.frame_costs
                .get(((frames as f64 * p) as usize).min(frames.saturating_sub(1)))
                .copied()
        };
        serde_json::json!({
            "seconds": seconds,
            "ticks": self.ticks,
            "frames": frames,
            "fps": frames as f64 / seconds.max(1e-9),
            "mainCpuMs": self.cpu.as_secs_f64() * 1000.0,
            "mainCpuMsPerFrame": if frames > 0 { self.frame_costs.iter().sum::<f64>() / frames as f64 } else { 0.0 },
            "p50Ms": at(0.5),
            "p95Ms": at(0.95),
            "mainCpuPercent": 100.0 * self.cpu.as_secs_f64() / seconds.max(1e-9),
            "sidebarRenders": self.sidebar,
            "transcriptRenders": self.transcript,
            "shellNotifies": self.notifies,
            "stateNotifies": self.states,
        })
    }
}

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<_> = std::env::args().collect();
    anyhow::ensure!(
        args.len() == 3,
        "Usage: frame-bench FRAMES_JSON OUTPUT_JSON"
    );
    let frames: Vec<Frame> = serde_json::from_slice(&std::fs::read(&args[1])?)?;
    anyhow::ensure!(!frames.is_empty(), "Empty replay");
    let data = tempfile::tempdir()?;
    let native = gpui_platform::current_platform(true);
    let platform = gpui::bench_platform(
        Some(Box::new(gpui_platform::current_headless_renderer)),
        native.text_system(),
    );
    let executor = platform.background_executor();
    let handles = Rc::new(RefCell::new(None));
    let captured = handles.clone();
    let data_dir = data.path().to_path_buf();
    let app = gpui::Application::with_platform(platform)
        .with_assets(icons::Assets)
        .run_embedded(move |cx| {
            gpui_tokio::init(cx);
            let settings = settings::UiSettings::default();
            settings::init(settings.clone(), data_dir.clone(), cx);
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
            theme_library::init(data_dir.clone(), cx);
            appearance::init(
                appearance::AppearanceMode::Dark,
                settings.theme_selection,
                settings.accent,
                halterio_theme::SurfacePreference::Frosted,
                cx,
            );
            history::init(
                settings.git_history_columns.clone(),
                settings.git_history_column_widths.clone(),
                settings.git_history_column_order.clone(),
                settings.git_history_author_display,
                cx,
            );
            // FRAME_BENCH_REDUCED=1 holds every animation still, so frames
            // from different builds compare pixel for pixel.
            let reduce = if std::env::var_os("FRAME_BENCH_REDUCED").is_some() {
                motion::ReduceMotion::On
            } else {
                settings.reduce_motion
            };
            motion::init(reduce, settings.pause_animations_in_background, cx);
            composer::init(cx, halterio_ui::settings::ComposerSendBehavior::default());
            terminal::panel::init(cx);
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.connection = halterio_proto::view::ConnectionStatus::Ready;
                state.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
                state.selected_chat = Some("bench".into());
                state.selected_space = Some("project".into());
                state.auto_selected = true;
                state.chats_synced = true;
                state.spaces_synced = true;
                state.spaces = vec![
                    serde_json::from_value(serde_json::json!({
                        "id":"project", "deviceId":"local", "path":"/tmp/frame-bench",
                        "createdAt":"2026-10-27T00:00:00Z"
                    }))
                    .unwrap(),
                ];
                state.chats = vec![
                    serde_json::from_value(serde_json::json!({
                        "id":"bench", "deviceId":"local", "spaceId":"project", "title":"Performance bench",
                        "archived":false, "createdAt":"2026-10-27T00:00:00Z",
                        "config":{"harness":"claude-code", "model":"claude-haiku-4-5", "reasoning":null, "sandbox":"workspace-write"}
                    }))
                    .unwrap(),
                ];
                let sessions = std::env::var("FRAME_BENCH_SESSIONS")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(25);
                for index in 0..sessions.saturating_sub(1) {
                    let mut chat = state.chats[0].clone();
                    chat.id = format!("earlier-{index}");
                    chat.title = Some(format!("Earlier conversation {}", index + 1));
                    state.chats.push(chat);
                }
                state
            });
            let boot = EngineBootConfig {
                data_dir: data_dir.clone(),
                ipc_port: 0,
                edge_url: String::new(),
                edge_token: None,
                org_id: None,
                workos_client_id: None,
                default_harness: HarnessId::ClaudeCode,
            };
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(0.), px(0.)),
                            size(px(1320.), px(880.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            *captured.borrow_mut() = Some((state, window));
        });
    let (state, window) = handles.borrow_mut().take().unwrap();
    let state_notifies = Rc::new(std::cell::Cell::new(0u64));
    let observed = state_notifies.clone();
    let _state_probe =
        app.update(|cx| cx.observe(&state, move |_, _| observed.set(observed.get() + 1)));
    let dispatcher = executor.dispatcher().as_bench().unwrap();
    let set_working = |working: bool, cx: &mut gpui::App| {
        state.update(cx, |state, cx| {
            state.apply_sessions(vec![halterio_proto::Session {
                last_completed_turn: None,
                last_turn_outcome: None,
                terminal_activity: None,
                running_subagents: 0,
                open_dialogs: Vec::new(),
                chat_id: "bench".into(),
                device_id: "local".into(),
                status: if working {
                    halterio_proto::SessionStatus::Working
                } else {
                    halterio_proto::SessionStatus::Idle
                },
                started_at: Some(chrono::Utc::now()),
                updated_at: chrono::Utc::now(),
            }]);
            cx.notify();
        })
    };
    // One tick of the simulated display: due timers and effects, a draw when
    // something is dirty, then present.
    let tick = |scenario: &mut Scenario, before: &mut dyn FnMut()| {
        objc::rc::autoreleasepool(|| {
            let cpu = thread_cpu();
            let shells = render_counts::get("shell");
            let sidebars = render_counts::get("sidebar");
            let transcripts = render_counts::get("transcript");
            let notifies = render_counts::get("shell-notify");
            let states = state_notifies.get();
            before();
            app.update(|cx| {
                window
                    .update(cx, |_, window, cx| {
                        window.simulate_next_frame(cx);
                    })
                    .unwrap()
            });
            dispatcher.run_until_idle();
            app.update(|cx| {
                window
                    .update(cx, |_, window, _| window.present_if_needed())
                    .unwrap()
            });
            let spent = thread_cpu().saturating_sub(cpu);
            scenario.ticks += 1;
            scenario.cpu += spent;
            if render_counts::get("shell") > shells {
                scenario.frame_costs.push(spent.as_secs_f64() * 1000.0);
            }
            scenario.sidebar += render_counts::get("sidebar") - sidebars;
            scenario.transcript += render_counts::get("transcript") - transcripts;
            scenario.notifies += render_counts::get("shell-notify") - notifies;
            scenario.states += state_notifies.get() - states;
        });
        std::thread::sleep(Duration::from_millis(8));
    };
    // The one being worked in: an inactive window moves in slow steps.
    app.update(|cx| {
        window
            .update(cx, |_, window, _| window.activate_window())
            .unwrap()
    });
    let mut warmup = Scenario::default();
    for _ in 0..120 {
        tick(&mut warmup, &mut || {});
    }

    // stream
    let mut stream = Scenario {
        started: Some(Instant::now()),
        ..Default::default()
    };
    let start = Instant::now();
    let first_at = frames[0].at;
    let mut pending = frames.into_iter().peekable();
    app.update(|cx| set_working(true, cx));
    let mut quiet_since: Option<Instant> = None;
    // FRAME_BENCH_SHOTS=DIR saves the window 3 s into the stream, behind
    // another window and right after coming back to it.
    let shoot = |dir: &std::path::Path, name: &str| -> anyhow::Result<()> {
        std::fs::create_dir_all(dir)?;
        let image = app.update(|cx| {
            window
                .update(cx, |_, window, _| window.render_to_image())
                .unwrap()
        })?;
        image.save(dir.join(name).with_extension("png"))?;
        Ok(())
    };
    let shots = std::env::var_os("FRAME_BENCH_SHOTS").map(std::path::PathBuf::from);
    let mut shot_taken = false;
    loop {
        if let Some(dir) = shots.as_ref().filter(|_| !shot_taken)
            && start.elapsed() > Duration::from_secs(3)
        {
            shot_taken = true;
            shoot(dir, "stream")?;
        }
        let drawn = stream.frame_costs.len();
        tick(&mut stream, &mut || {
            let elapsed = start.elapsed().as_millis() as u64;
            while pending.peek().is_some_and(|f| f.at - first_at <= elapsed) {
                let frame = pending.next().unwrap();
                app.update(|cx| {
                    state.update(cx, |state, cx| {
                        state.receive_transcript_frame(frame.frame, cx).unwrap();
                    })
                });
                if pending.peek().is_none() {
                    app.update(|cx| set_working(false, cx));
                }
            }
        });
        // Through the paced reveal: done once nothing has drawn for 1 s.
        if pending.peek().is_none() {
            if stream.frame_costs.len() > drawn {
                quiet_since = None;
            } else if quiet_since.get_or_insert_with(Instant::now).elapsed()
                > Duration::from_secs(1)
            {
                break;
            }
        }
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(180),
            "stream never settled"
        );
    }

    let event = |input: gpui::PlatformInput| {
        app.update(|cx| {
            cx.update_window(window.into(), |_, window, cx| {
                window.dispatch_event(input, cx);
            })
            .unwrap()
        })
    };
    // scroll: 4 × 60 wheel steps of 40 px, up then down.
    let mut scroll = Scenario {
        started: Some(Instant::now()),
        ..Default::default()
    };
    for step in 0..240 {
        let dy = if (step / 60) % 2 == 0 { 40.0 } else { -40.0 };
        tick(&mut scroll, &mut || {
            event(gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                position: gpui::point(px(820.), px(400.)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(dy))),
                modifiers: gpui::Modifiers::default(),
                touch_phase: gpui::TouchPhase::Moved,
            }))
        });
    }
    for _ in 0..120 {
        tick(&mut Scenario::default(), &mut || {});
    }

    // hover: down and back up the sidebar rows, twice.
    let mut hover = Scenario {
        started: Some(Instant::now()),
        ..Default::default()
    };
    for step in 0..240 {
        let phase = (step % 120) as f32 / 60.0;
        let t = if phase <= 1.0 { phase } else { 2.0 - phase };
        tick(&mut hover, &mut || {
            event(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: gpui::point(px(120.), px(120. + t * 640.)),
                ..Default::default()
            }))
        });
    }
    for _ in 0..120 {
        tick(&mut Scenario::default(), &mut || {});
    }

    // working: an agent runs (spinner, titlebar sweep), nothing else changes.
    app.update(|cx| set_working(true, cx));
    let mut working = Scenario {
        started: Some(Instant::now()),
        ..Default::default()
    };
    for _ in 0..375 {
        tick(&mut working, &mut || {});
    }
    let front = app.update(|cx| {
        cx.open_window(WindowOptions::default(), |window, cx| {
            window.activate_window();
            cx.new(|_| gpui::Empty)
        })
        .unwrap()
    });
    for _ in 0..120 {
        tick(&mut Scenario::default(), &mut || {});
    }
    let mut background = Scenario {
        started: Some(Instant::now()),
        ..Default::default()
    };
    for _ in 0..375 {
        tick(&mut background, &mut || {});
    }
    if let Some(dir) = &shots {
        shoot(dir, "background")?;
    }
    app.update(|cx| {
        front
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        window
            .update(cx, |_, window, _| window.activate_window())
            .unwrap()
    });
    tick(&mut Scenario::default(), &mut || {});
    if let Some(dir) = &shots {
        shoot(dir, "back")?;
    }
    app.update(|cx| set_working(false, cx));
    for _ in 0..120 {
        tick(&mut Scenario::default(), &mut || {});
    }

    // idle
    let mut idle = Scenario {
        started: Some(Instant::now()),
        ..Default::default()
    };
    for _ in 0..375 {
        tick(&mut idle, &mut || {});
    }

    let report = serde_json::json!({
        "stream": stream.report(),
        "scroll": scroll.report(),
        "hover": hover.report(),
        "working": working.report(),
        "working-background": background.report(),
        "idle": idle.report(),
    });
    std::fs::write(&args[2], serde_json::to_vec_pretty(&report)?)?;
    println!("{report}");
    drop(state);
    app.update(|cx| cx.quit());
    drop(app);
    Ok(())
}
