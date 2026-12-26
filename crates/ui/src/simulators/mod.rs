//! The Simulators surface of the session side pane, after t3code's Device
//! panel: iOS Simulators and Android Emulators on this computer, live and
//! interactive. The engine (`halterio_engine::simulators`) installs and runs
//! Expo Device Hub; this panel walks the user through turning it on, shows
//! what each platform needs, lists the simulators, and streams the one that
//! is open (`stream.rs`).
//!
//! First use is a three-step setup, as in t3code: the device hub (nothing
//! is downloaded or started before the user turns it on), simulator support
//! for iOS and Android, and whether agents may use simulators. After that
//! the surface lists simulators by platform; opening one boots it if needed
//! and shows its screen, which takes clicks, drags, scrolling and typing.
//!
//! One panel per window, shared by every chat's side pane. A stream runs
//! only while its viewer is on screen.

pub mod keys;
#[cfg(target_os = "macos")]
mod screen_layer;
pub mod stream;
#[cfg(target_os = "macos")]
mod videotoolbox;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Render, ScrollWheelEvent,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use halterio_engine::simulators::{
    HubStatus, PlatformSupport, Simulator, SimulatorPlatform, SimulatorsView,
};
use halterio_rpc::{RpcError, methods};

use crate::icons::{self, icon};
use crate::settings::widgets::{self, ActionTone};
use crate::state::AppState;
use crate::theme::Theme;
use stream::{Button, Input, StreamStatus, TouchPhase};

/// A hidden viewer's stream stops after this long off screen.
const HIDDEN_GRACE: Duration = Duration::from_secs(3);
/// How often a visible list re-reads simulators started elsewhere.
const LIST_REFRESH: Duration = Duration::from_secs(15);
/// A scroll gesture ends after this long without wheel events.
const SCROLL_IDLE: Duration = Duration::from_millis(140);

/// Asks the shell to show the surface: an agent opened a simulator for the
/// chat in `caller`.
pub enum SimulatorsPanelEvent {
    AgentOpened { caller: Option<String> },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Hub,
    Platforms,
    Agents,
}

impl Step {
    const ALL: [Step; 3] = [Step::Hub, Step::Platforms, Step::Agents];

    fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    fn title(self) -> &'static str {
        match self {
            Step::Hub => "Device hub",
            Step::Platforms => "Simulators",
            Step::Agents => "Agent access",
        }
    }
}

/// The simulator on screen.
#[derive(Clone, PartialEq, Eq)]
struct Selection {
    platform: SimulatorPlatform,
    id: String,
    name: String,
}

struct ActiveStream {
    selection: Selection,
    handle: stream::StreamHandle,
    snapshot: stream::Snapshot,
    _task: Task<()>,
}

/// A synthetic drag standing in for a trackpad scroll.
struct ScrollGesture {
    origin: (f32, f32),
    offset: (f32, f32),
    generation: u64,
}

pub struct SimulatorsPanel {
    state: Option<gpui::Entity<AppState>>,
    view: Option<SimulatorsView>,
    /// The engine has no simulator RPCs (an older engine).
    unsupported: bool,
    step: Step,
    /// The setup reopened from the list.
    setup_open: bool,
    selected: Option<Selection>,
    opening: Option<String>,
    error: Option<String>,
    stream: Option<ActiveStream>,
    focus: FocusHandle,
    /// Where the frame was painted last, for mapping the pointer.
    screen_rect: Rc<Cell<Option<Bounds<Pixels>>>>,
    touching: bool,
    scroll: Option<ScrollGesture>,
    scroll_generation: u64,
    last_render: Instant,
    last_list: Option<Instant>,
    agent_seq: Option<u64>,
    pending: bool,
    /// The engine's view is wanted: the surface was shown, or agents may
    /// open simulators.
    watching: bool,
    watch_task: Option<Task<()>>,
    action_task: Option<Task<()>>,
    screenshot_task: Option<Task<()>>,
    tick_task: Option<Task<()>>,
    /// The device's screen as a native layer (iOS on macOS), mounted on
    /// first use.
    #[cfg(target_os = "macos")]
    screen_layer: Option<Rc<screen_layer::ScreenLayer>>,
    /// Whether the shell shows this surface; a native layer hides otherwise.
    presented: bool,
    /// How much of the pane's right side the Files panel covers.
    occlusion: Pixels,
    _state_sub: Option<Subscription>,
}

impl EventEmitter<SimulatorsPanelEvent> for SimulatorsPanel {}

impl Focusable for SimulatorsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Simulators run where the viewport's engine runs: this computer.
pub fn offered() -> bool {
    cfg!(any(target_os = "macos", windows, target_os = "linux"))
}

impl SimulatorsPanel {
    pub fn new(state: gpui::Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&state, |panel: &mut Self, _, cx| panel.watch(cx));
        let mut panel = Self::empty(cx);
        panel.state = Some(state);
        panel._state_sub = Some(sub);
        // Until the surface is first shown, watch only when an agent may
        // open a simulator for a chat (the surface then opens by itself).
        panel.watching = crate::settings::data_dir(cx)
            .is_some_and(|dir| halterio_engine::simulators::saved_settings(&dir).agent_access);
        panel.watch(cx);
        panel.start_ticking(cx);
        panel
    }

    fn empty(cx: &mut Context<Self>) -> Self {
        SimulatorsPanel {
            state: None,
            view: None,
            unsupported: false,
            step: Step::Hub,
            setup_open: false,
            selected: None,
            opening: None,
            error: None,
            stream: None,
            focus: cx.focus_handle(),
            screen_rect: Rc::new(Cell::new(None)),
            touching: false,
            scroll: None,
            scroll_generation: 0,
            last_render: Instant::now(),
            last_list: None,
            agent_seq: None,
            pending: false,
            watching: false,
            watch_task: None,
            action_task: None,
            screenshot_task: None,
            tick_task: None,
            #[cfg(target_os = "macos")]
            screen_layer: None,
            presented: true,
            occlusion: px(0.0),
            _state_sub: None,
        }
    }

    /// A panel without an engine showing `view` (fixtures). `step` opens
    /// the setup at that step; `frame` shows a viewer with that screen.
    pub fn detached(
        view: SimulatorsView,
        step: Option<usize>,
        frame: Option<(Simulator, image::RgbaImage)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut panel = Self::empty(cx);
        if let Some(step) = step {
            panel.setup_open = true;
            panel.step = Step::ALL[step.min(2)];
        }
        panel.view = Some(view);
        if let Some((simulator, rgba)) = frame {
            let selection = Selection {
                platform: simulator.platform,
                id: simulator.id.clone(),
                name: simulator.name.clone(),
            };
            let mut rgba = rgba;
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            let (width, height) = rgba.dimensions();
            let handle = stream::StreamHandle::detached();
            panel.selected = Some(selection.clone());
            panel.stream = Some(ActiveStream {
                selection,
                handle,
                snapshot: stream::Snapshot {
                    status: StreamStatus::Streaming,
                    frame: Some(stream::Frame {
                        pixels: stream::Pixels::Image(std::sync::Arc::new(gpui::RenderImage::new(
                            [image::Frame::new(rgba)],
                        ))),
                        width,
                        height,
                    }),
                    input: true,
                    screen: None,
                },
                _task: Task::ready(()),
            });
        }
        panel
    }

    fn engine(&self, cx: &App) -> Option<crate::state::EngineHandle> {
        self.state.as_ref()?.read(cx).engine().cloned()
    }

    /// Stream the engine's view, reconnecting with backoff.
    fn watch(&mut self, cx: &mut Context<Self>) {
        if !self.watching || self.watch_task.is_some() || self.unsupported {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            let mut retry = 1;
            loop {
                match engine
                    .client()
                    .subscribe_checked(methods::WATCH_SIMULATORS, serde_json::json!({}))
                    .await
                {
                    Ok(mut stream) => {
                        while let Some(value) = stream.recv().await {
                            retry = 1;
                            let Ok(view) = serde_json::from_value::<SimulatorsView>(value) else {
                                continue;
                            };
                            if this.update(cx, |panel, cx| panel.apply(view, cx)).is_err() {
                                return;
                            }
                        }
                    }
                    Err(RpcError::UnknownMethod(_)) => {
                        let _ = this.update(cx, |panel, cx| {
                            panel.unsupported = true;
                            cx.notify();
                        });
                        return;
                    }
                    Err(_) => {}
                }
                cx.background_executor()
                    .timer(Duration::from_secs(retry))
                    .await;
                retry = (retry * 2).min(15);
            }
        }));
    }

    fn apply(&mut self, view: SimulatorsView, cx: &mut Context<Self>) {
        let first = self.view.is_none();
        // An agent opened a simulator: show it, once per open.
        let seq = view.agent_opened.as_ref().map(|a| a.seq);
        if let Some(opened) = &view.agent_opened
            && self.agent_seq.is_some_and(|seen| opened.seq > seen)
        {
            if let Some(simulator) = view
                .simulators
                .iter()
                .find(|s| s.id == opened.device_id && s.platform == opened.platform)
            {
                self.select(simulator, cx);
            }
            cx.emit(SimulatorsPanelEvent::AgentOpened {
                caller: opened.caller.clone(),
            });
        }
        if seq.is_some() || self.agent_seq.is_none() {
            self.agent_seq = Some(seq.unwrap_or(0));
        }
        // A hub that restarted has a new endpoint: reconnect the viewer.
        let endpoint_changed = self.view.as_ref().map(|v| &v.endpoint) != Some(&view.endpoint);
        // The open simulator was powered off elsewhere.
        if let Some(selection) = &self.selected
            && view.listed
            && !view
                .simulators
                .iter()
                .any(|s| s.id == selection.id && s.booted)
            && self.opening.is_none()
            && !view.busy.contains(&selection.id)
        {
            self.selected = None;
        }
        if endpoint_changed || self.selected.is_none() {
            self.stop_stream(cx);
        }
        let start_hub = first && view.settings.enabled;
        self.view = Some(view);
        if start_hub {
            self.refresh(cx);
        }
        cx.notify();
    }

    fn start_ticking(&mut self, cx: &mut Context<Self>) {
        self.tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |panel, cx| panel.tick(cx)).is_err() {
                    return;
                }
            }
        }));
    }

    /// Stop a stream nobody sees; keep a visible list current.
    fn tick(&mut self, cx: &mut Context<Self>) {
        // A native screen takes frames without re-rendering the panel, so a
        // quiet panel is not a hidden one: the shell says when it is.
        let hidden = !self.presented
            || (!self.shows_native_screen() && self.last_render.elapsed() > HIDDEN_GRACE);
        if hidden && self.stream.is_some() {
            self.stop_stream(cx);
        }
        let ready = self
            .view
            .as_ref()
            .is_some_and(|v| v.hub == HubStatus::Ready && v.settings.onboarding_completed);
        let stale = self.last_list.is_none_or(|at| at.elapsed() > LIST_REFRESH);
        if !hidden && ready && stale && self.selected.is_none() && !self.pending {
            self.refresh(cx);
        }
    }

    fn stop_stream(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some(layer) = &self.screen_layer {
            layer.hide();
            layer.sink().clear();
        }
        if let Some(active) = self.stream.take()
            && let Some(image) = active.snapshot.frame.as_ref().and_then(|f| f.image())
        {
            cx.drop_image(image.clone(), None);
        }
        self.screen_rect.set(None);
        self.touching = false;
        self.scroll = None;
    }

    fn call(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<serde_json::Value, String>, &mut Context<Self>) + 'static,
    ) {
        let Some(engine) = self.engine(cx) else {
            return;
        };
        self.pending = true;
        cx.notify();
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(method, params)
                .await
                .map_err(|e| match e {
                    RpcError::Failed(message) => message,
                    other => other.to_string(),
                });
            let _ = this.update(cx, |panel, cx| {
                panel.pending = false;
                done(panel, result, cx);
                cx.notify();
            });
        }));
    }

    fn configure(&mut self, patch: serde_json::Value, cx: &mut Context<Self>) {
        self.error = None;
        self.call(
            methods::CONFIGURE_SIMULATORS,
            patch,
            cx,
            |panel, result, _| {
                if let Err(message) = result {
                    panel.error = Some(message);
                }
            },
        );
    }

    /// Save the setup as done, then list. The refresh waits for the save:
    /// a new call replaces `action_task`, which would cancel it.
    fn finish_setup(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.call(
            methods::CONFIGURE_SIMULATORS,
            serde_json::json!({ "onboardingCompleted": true }),
            cx,
            |panel, result, cx| match result {
                Ok(_) => {
                    panel.setup_open = false;
                    panel.refresh(cx);
                }
                Err(message) => panel.error = Some(message),
            },
        );
    }

    /// Save the device's screen to the Desktop and copy it, as Simulator's
    /// Save Screen does. Its own task: it must not cancel an open or power off.
    fn screenshot(&mut self, selection: &Selection, cx: &mut Context<Self>) {
        if self.screenshot_task.is_some() {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            if let Some(state) = &self.state {
                crate::user_error::toast_engine_unavailable(state, cx);
            }
            return;
        };
        let params = serde_json::json!({ "platform": selection.platform, "id": selection.id });
        let file = screenshot_file_name(&selection.name, chrono::Local::now());
        self.screenshot_task = Some(cx.spawn(async move |this, cx| {
            let png = engine
                .client()
                .call(methods::SIMULATOR_SCREENSHOT, params)
                .await
                .map_err(|e| match e {
                    RpcError::Failed(message) => message,
                    other => other.to_string(),
                })
                .and_then(|value| {
                    use base64::Engine as _;
                    let data = value["image"]["data"].as_str().unwrap_or_default();
                    base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .map_err(|e| crate::user_error::logged("Couldn’t read the screenshot.", &e))
                });
            let saved = match png {
                Ok(png) => {
                    let path = screenshots_dir().join(&file);
                    let write = (path.clone(), png.clone());
                    cx.background_executor()
                        .spawn(async move { std::fs::write(&write.0, &write.1) })
                        .await
                        .map(|()| (path, png))
                        .map_err(|e| crate::user_error::logged("Couldn’t save the screenshot.", &e))
                }
                Err(message) => Err(message),
            };
            let _ = this.update(cx, |panel, cx| {
                panel.screenshot_task = None;
                match saved {
                    Ok((path, png)) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_image(
                            &gpui::Image::from_bytes(gpui::ImageFormat::Png, png),
                        ));
                        crate::toast::show_with_action(
                            cx,
                            crate::toast::ToastKind::Success,
                            "Screenshot copied and saved to the Desktop",
                            "Show in Finder",
                            move |_, cx| cx.reveal_path(&path),
                        );
                    }
                    Err(message) => crate::toast::error(cx, message),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// List simulators; starts the hub when it is on.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.last_list = Some(Instant::now());
        self.call(
            methods::REFRESH_SIMULATORS,
            serde_json::json!({}),
            cx,
            |panel, result, _| {
                // Hub failures show from the view's own status.
                if let Err(message) = result
                    && panel
                        .view
                        .as_ref()
                        .is_some_and(|v| v.hub == HubStatus::Ready)
                {
                    panel.error = Some(message);
                }
            },
        );
    }

    /// Open a simulator: boot it when off, then show it.
    fn select(&mut self, simulator: &Simulator, cx: &mut Context<Self>) {
        self.error = None;
        self.stop_stream(cx);
        self.selected = Some(Selection {
            platform: simulator.platform,
            id: simulator.id.clone(),
            name: simulator.name.clone(),
        });
        self.opening = Some(simulator.id.clone());
        let params = serde_json::json!({ "platform": simulator.platform, "id": simulator.id });
        self.call(methods::OPEN_SIMULATOR, params, cx, |panel, result, cx| {
            panel.opening = None;
            match result
                .and_then(|v| serde_json::from_value::<Simulator>(v).map_err(|e| e.to_string()))
            {
                Ok(opened) => {
                    // An AVD boots into an emulator serial.
                    panel.selected = Some(Selection {
                        platform: opened.platform,
                        id: opened.id,
                        name: opened.name,
                    });
                }
                Err(message) => {
                    panel.selected = None;
                    panel.error = Some(message);
                }
            }
            panel.stop_stream(cx);
        });
    }

    fn shutdown(&mut self, platform: SimulatorPlatform, id: String, cx: &mut Context<Self>) {
        self.error = None;
        if self.selected.as_ref().is_some_and(|s| s.id == id) {
            self.selected = None;
            self.stop_stream(cx);
        }
        let params = serde_json::json!({ "platform": platform, "id": id });
        self.call(
            methods::SHUTDOWN_SIMULATOR,
            params,
            cx,
            |panel, result, _| {
                if let Err(message) = result {
                    panel.error = Some(message);
                }
            },
        );
    }

    fn back_to_list(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.opening = None;
        self.stop_stream(cx);
        cx.notify();
    }

    /// Start (or keep) the open simulator's stream.
    /// Whether the shell shows this surface, and how much of it the Files
    /// panel covers. Native content follows: GPUI stops painting a hidden
    /// surface, so it cannot hide the layer by itself.
    pub fn set_presented(&mut self, shown: bool, occlusion: Pixels) {
        self.presented = shown;
        self.occlusion = occlusion;
        if !shown {
            self.hide_screen_layer();
        }
    }

    /// Whether the device's screen is a native layer right now.
    pub fn shows_native_screen(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.screen_layer.is_some()
                && self.stream.as_ref().is_some_and(|s| {
                    s.snapshot
                        .frame
                        .as_ref()
                        .is_some_and(|f| matches!(f.pixels, stream::Pixels::Layer))
                })
        }
        #[cfg(not(target_os = "macos"))]
        false
    }

    fn hide_screen_layer(&self) {
        #[cfg(target_os = "macos")]
        if let Some(layer) = &self.screen_layer {
            layer.hide();
        }
    }

    /// The native screen for iOS on macOS, mounted once per panel.
    fn screen_sink(
        &mut self,
        platform: SimulatorPlatform,
        window: &mut Window,
    ) -> Option<stream::ScreenSink> {
        #[cfg(target_os = "macos")]
        {
            if platform != SimulatorPlatform::Ios {
                return None;
            }
            if self.screen_layer.is_none() {
                match screen_layer::ScreenLayer::mount(window) {
                    Ok(layer) => self.screen_layer = Some(Rc::new(layer)),
                    Err(e) => {
                        tracing::warn!(target: "halterio_ui::simulators", "native screen unavailable: {e}");
                        return None;
                    }
                }
            }
            self.screen_layer.as_ref().map(|layer| layer.sink())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (platform, window);
            None
        }
    }

    fn ensure_stream(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.selected.clone() else {
            return;
        };
        if self.opening.is_some() {
            return;
        }
        if self
            .stream
            .as_ref()
            .is_some_and(|s| s.selection == selection)
        {
            return;
        }
        let Some(endpoint) = self.view.as_ref().and_then(|v| v.endpoint.clone()) else {
            return;
        };
        self.stop_stream(cx);
        let screen = self.screen_sink(selection.platform, window);
        let (handle, mut snapshots) = stream::start(
            &gpui_tokio::Tokio::handle(cx),
            endpoint,
            selection.platform,
            selection.id.clone(),
            &selection.name,
            screen,
        );
        let task = cx.spawn(async move |this, cx| {
            while snapshots.changed().await.is_ok() {
                let snapshot = snapshots.borrow_and_update().clone();
                let applied = this.update(cx, |panel, cx| {
                    let Some(active) = panel.stream.as_mut() else {
                        return;
                    };
                    let previous = std::mem::replace(&mut active.snapshot, snapshot);
                    let new = active.snapshot.frame.as_ref().and_then(|f| f.image());
                    let replaced = previous
                        .frame
                        .as_ref()
                        .and_then(|f| f.image())
                        .filter(|old| new.is_none_or(|new| !std::sync::Arc::ptr_eq(old, new)));
                    if let Some(old) = replaced {
                        cx.drop_image(old.clone(), None);
                    }
                    cx.notify();
                });
                if applied.is_err() {
                    return;
                }
            }
        });
        self.stream = Some(ActiveStream {
            selection,
            handle,
            snapshot: stream::Snapshot::default(),
            _task: task,
        });
    }

    fn send(&self, input: Input) {
        if let Some(active) = &self.stream {
            active.handle.send(input);
        }
    }

    /// The pointer as 0..1 in the painted frame, when over it.
    fn normalized(&self, position: gpui::Point<Pixels>, clamp: bool) -> Option<(f32, f32)> {
        let rect = self.screen_rect.get()?;
        let x = (f32::from(position.x - rect.origin.x)) / f32::from(rect.size.width);
        let y = (f32::from(position.y - rect.origin.y)) / f32::from(rect.size.height);
        if clamp {
            return Some((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)));
        }
        ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some((x, y))
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        if let Some((x, y)) = self.normalized(event.position, false) {
            self.end_scroll();
            self.touching = true;
            self.send(Input::Touch {
                phase: TouchPhase::Begin,
                x,
                y,
            });
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, _: &mut Context<Self>) {
        if !self.touching {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            // The button came up outside the window.
            self.touching = false;
            if let Some((x, y)) = self.normalized(event.position, true) {
                self.send(Input::Touch {
                    phase: TouchPhase::End,
                    x,
                    y,
                });
            }
            return;
        }
        if let Some((x, y)) = self.normalized(event.position, true) {
            self.send(Input::Touch {
                phase: TouchPhase::Move,
                x,
                y,
            });
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if !self.touching {
            return;
        }
        self.touching = false;
        if let Some((x, y)) = self.normalized(event.position, true) {
            self.send(Input::Touch {
                phase: TouchPhase::End,
                x,
                y,
            });
        }
    }

    /// Trackpad and wheel scrolling: iOS takes them as its own HID scrolls
    /// (momentum and all, as a Mac trackpad scrolls an iPad); Android, which
    /// has no scroll input, as a finger dragging the screen.
    fn on_scroll(&mut self, event: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.touching {
            return;
        }
        let Some(rect) = self.screen_rect.get() else {
            return;
        };
        let delta = event.delta.pixel_delta(window.line_height());
        let ios = self
            .selected
            .as_ref()
            .is_some_and(|s| s.platform == SimulatorPlatform::Ios);
        if ios {
            let Some((x, y)) = self.normalized(event.position, false) else {
                return;
            };
            // GPUI's delta moves the content; a DOM wheel delta moves the view.
            let (dx, dy) = (
                -f32::from(delta.x) / f32::from(rect.size.width),
                -f32::from(delta.y) / f32::from(rect.size.height),
            );
            if dx != 0.0 || dy != 0.0 {
                self.send(Input::Scroll { x, y, dx, dy });
            }
            return;
        }
        let (dx, dy) = (
            f32::from(delta.x) / f32::from(rect.size.width),
            f32::from(delta.y) / f32::from(rect.size.height),
        );
        if self.scroll.is_none() {
            let Some(origin) = self.normalized(event.position, false) else {
                return;
            };
            self.send(Input::Touch {
                phase: TouchPhase::Begin,
                x: origin.0,
                y: origin.1,
            });
            self.scroll = Some(ScrollGesture {
                origin,
                offset: (0.0, 0.0),
                generation: 0,
            });
        }
        self.scroll_generation += 1;
        let generation = self.scroll_generation;
        let point = {
            let gesture = self.scroll.as_mut().expect("scroll gesture");
            gesture.offset.0 += dx;
            gesture.offset.1 += dy;
            gesture.generation = generation;
            (
                (gesture.origin.0 + gesture.offset.0).clamp(0.0, 1.0),
                (gesture.origin.1 + gesture.offset.1).clamp(0.0, 1.0),
            )
        };
        self.send(Input::Touch {
            phase: TouchPhase::Move,
            x: point.0,
            y: point.1,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SCROLL_IDLE).await;
            let _ = this.update(cx, |panel, _| {
                if panel
                    .scroll
                    .as_ref()
                    .is_some_and(|g| g.generation == generation)
                {
                    panel.end_scroll();
                }
            });
        })
        .detach();
    }

    fn end_scroll(&mut self) {
        if let Some(gesture) = self.scroll.take() {
            self.send(Input::Touch {
                phase: TouchPhase::End,
                x: (gesture.origin.0 + gesture.offset.0).clamp(0.0, 1.0),
                y: (gesture.origin.1 + gesture.offset.1).clamp(0.0, 1.0),
            });
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = &self.selected else {
            return;
        };
        let ios = selection.platform == SimulatorPlatform::Ios;
        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform && keystroke.key == "v" {
            let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                return;
            };
            if ios {
                for input in keys::ios_text(&text) {
                    self.send(input);
                }
            } else {
                self.send(Input::Text(text));
            }
            cx.stop_propagation();
            return;
        }
        if let Some(inputs) = keys::key_input(ios, keystroke) {
            for input in inputs {
                self.send(input);
            }
            cx.stop_propagation();
        }
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

fn note(theme: &Theme, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(12.0))
        .line_height(crate::typography::ui_rems(17.0))
        .text_color(theme.text_muted)
        .child(text.into())
}

fn heading(theme: &Theme, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(13.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.text)
        .child(text.into())
}

fn status_line(theme: &Theme, icon_path: &'static str, ok: bool, text: String) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            icon(icon_path)
                .size(px(13.0))
                .flex_none()
                .text_color(if ok { theme.success } else { theme.text_muted }),
        )
        .child(note(theme, text))
}

fn tool_button(
    theme: &Theme,
    id: &'static str,
    icon_path: &'static str,
    label: &'static str,
) -> gpui::Stateful<gpui::Div> {
    let accent = theme.accent;
    div()
        .id(id)
        .size(px(crate::surface_chrome::CONTROL_SIZE))
        .flex_none()
        .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_label(label)
        .tab_index(0)
        .focus_visible(move |s| s.border_2().border_color(accent))
        .tooltip(widgets::text_tooltip(label))
        .hover(|s| s.bg(crate::theme::wash(0.10)))
        .child(
            icon(icon_path)
                .size(px(crate::surface_chrome::ICON_SIZE))
                .text_color(theme.text_muted),
        )
}

/// `Simulator Screenshot - iPhone 16 - 2026-10-27 at 11.46.00.png`, the
/// name Simulator.app gives its screenshots.
fn screenshot_file_name(device: &str, at: chrono::DateTime<chrono::Local>) -> String {
    let device: String = device
        .chars()
        .map(|c| {
            if matches!(c, '/' | ':' | '\\') {
                '-'
            } else {
                c
            }
        })
        .collect();
    format!(
        "Simulator Screenshot - {device} - {}.png",
        at.format("%Y-%m-%d at %H.%M.%S")
    )
}

/// The Desktop, or the home folder when there is none.
fn screenshots_dir() -> std::path::PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let desktop = home.join("Desktop");
    if desktop.is_dir() { desktop } else { home }
}

fn centered(content: impl IntoElement) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(
            div()
                .max_w(px(340.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(content),
        )
        .into_any_element()
}

/// What a platform row says in setup: what to install, or that it is ready.
pub fn platform_status(view: &SimulatorsView, platform: SimulatorPlatform) -> (bool, String) {
    let support: Option<&PlatformSupport> = view.platforms.iter().find(|p| p.platform == platform);
    let Some(support) = support else {
        return (false, "Checking…".into());
    };
    if !support.available {
        return (
            false,
            support
                .reason
                .clone()
                .unwrap_or_else(|| format!("{} support was not detected.", platform.label())),
        );
    }
    let count = view
        .simulators
        .iter()
        .filter(|s| s.platform == platform)
        .count();
    if view.listed && count == 0 {
        return (
            false,
            match platform {
                SimulatorPlatform::Ios => "Xcode is installed, but no iOS Simulator is available. \
                    Install a runtime in Xcode Settings → Components."
                    .into(),
                SimulatorPlatform::Android => "The Android SDK is installed, but no virtual \
                    device exists. Create one in Android Studio → Device Manager."
                    .into(),
            },
        );
    }
    let what = match platform {
        SimulatorPlatform::Ios => "Xcode and iOS Simulator are available",
        SimulatorPlatform::Android => "The Android SDK and Emulator are available",
    };
    if view.listed {
        let noun = match (platform, count) {
            (SimulatorPlatform::Ios, 1) => "simulator",
            (SimulatorPlatform::Ios, _) => "simulators",
            (SimulatorPlatform::Android, 1) => "emulator",
            (SimulatorPlatform::Android, _) => "emulators",
        };
        (true, format!("{what} · {count} {noun}."))
    } else {
        (true, format!("{what}."))
    }
}

impl SimulatorsPanel {
    pub fn tab_title(&self) -> SharedString {
        match &self.selected {
            Some(selection) => format!("Simulators · {}", selection.name).into(),
            None => "Simulators".into(),
        }
    }

    pub fn busy(&self) -> bool {
        self.opening.is_some()
            || self.view.as_ref().is_some_and(|v| {
                matches!(v.hub, HubStatus::Installing | HubStatus::Starting) || !v.busy.is_empty()
            })
    }

    fn hub_line(&self, theme: &Theme, view: &SimulatorsView) -> Option<gpui::Div> {
        let detail = view.detail.clone();
        Some(match view.hub {
            HubStatus::Installing => status_line(
                theme,
                icons::DOWNLOAD,
                false,
                detail.unwrap_or_else(|| "Installing the device hub…".into()),
            ),
            HubStatus::Starting => status_line(
                theme,
                icons::REFRESH,
                false,
                detail.unwrap_or_else(|| "Starting the device hub…".into()),
            ),
            HubStatus::Ready => {
                status_line(theme, icons::CHECK, true, "The device hub is ready.".into())
            }
            HubStatus::Failed => {
                return Some(
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.danger)
                        .child(SharedString::from(
                            detail.unwrap_or_else(|| "The device hub did not start.".into()),
                        )),
                );
            }
            HubStatus::Stopped if view.settings.enabled => status_line(
                theme,
                icons::REFRESH,
                false,
                "Starting the device hub…".into(),
            ),
            HubStatus::Stopped => return None,
        })
    }

    fn render_setup(&mut self, view: &SimulatorsView, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let step = self.step;
        let enabled = view.settings.enabled;
        let ready = view.hub == HubStatus::Ready;
        let steps =
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .children(Step::ALL.iter().enumerate().map(|(ix, s)| {
                    let current = *s == step;
                    let reachable = ix <= step.index() || (ready && ix <= step.index() + 1);
                    div()
                        .id(("simulators-setup-step", ix))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded_full()
                        .text_size(crate::typography::ui_rems(11.0))
                        .bg(if current {
                            theme.wash(0.10)
                        } else {
                            gpui::transparent_black()
                        })
                        .text_color(if current {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .role(gpui::Role::Button)
                        .aria_selected(current)
                        .when(reachable && !current, |el| {
                            let target = *s;
                            el.cursor_pointer()
                                .hover(|st| st.bg(crate::theme::wash(0.06)))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.step = target;
                                    cx.notify();
                                }))
                        })
                        .child(SharedString::from(format!("{}. {}", ix + 1, s.title())))
                }));

        let switch_row =
            |id: &'static str,
             on: bool,
             label: &'static str,
             text: &'static str,
             disabled: bool,
             toggle: fn(&mut Self, bool, &mut Context<Self>),
             cx: &mut Context<Self>| {
                let theme = Theme::of(cx).clone();
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(16.0))
                    .child(div().flex_1().min_w_0().child(note(&theme, text)))
                    .child(
                        div()
                            .id(id)
                            .flex_none()
                            .role(gpui::Role::Switch)
                            .aria_label(label)
                            .aria_toggled(on.into())
                            .tab_index(0)
                            .when(disabled, |el| el.opacity(0.5))
                            .when(!disabled, |el| {
                                el.cursor_pointer().on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| toggle(this, !on, cx),
                                ))
                            })
                            .child(widgets::toggle_switch(&theme, on, id)),
                    )
            };

        let pending = self.pending;
        let body: AnyElement = match step {
            Step::Hub => div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(heading(&theme, "Turn on the device hub"))
                .child(switch_row(
                    "simulators-hub-switch",
                    enabled,
                    "Turn on the device hub",
                    "Simulators run on this computer through Expo Device Hub. Turning it on \
                     installs the hub with npm into Halterio’s tools folder, if it is not there \
                     yet, and runs it here, reachable only by Halterio.",
                    pending || matches!(view.hub, HubStatus::Installing | HubStatus::Starting),
                    |this, on, cx| {
                        let patch = if on {
                            serde_json::json!({ "enabled": true })
                        } else {
                            serde_json::json!({ "enabled": false, "agentAccess": false })
                        };
                        this.configure(patch, cx);
                    },
                    cx,
                ))
                .when(!enabled && view.hub_installed, |el| {
                    el.child(note(
                        &theme,
                        format!(
                            "Device hub {} is already installed and will be reused.",
                            view.hub_version
                        ),
                    ))
                })
                .children(self.hub_line(&theme, view))
                .when(view.hub == HubStatus::Failed, |el| {
                    el.child(
                        widgets::text_action(&theme, ActionTone::Filled, "Try again")
                            .id("simulators-hub-retry")
                            .self_start()
                            .role(gpui::Role::Button)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx))),
                    )
                })
                .into_any_element(),
            Step::Platforms => {
                let row = |platform: SimulatorPlatform| {
                    let (ok, message) = platform_status(view, platform);
                    div()
                        .flex()
                        .gap(px(8.0))
                        .px(px(12.0))
                        .py(px(9.0))
                        .rounded(px(8.0))
                        .bg(theme.wash(0.04))
                        .child(
                            icon(if ok { icons::CHECK } else { icons::INFO_CIRCLE })
                                .size(px(14.0))
                                .mt(px(1.0))
                                .flex_none()
                                .text_color(if ok { theme.success } else { theme.text_muted }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(heading(&theme, platform.label()))
                                .child(note(&theme, message)),
                        )
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(heading(&theme, "Check simulator support"))
                    .child(row(SimulatorPlatform::Ios))
                    .child(row(SimulatorPlatform::Android))
                    .children(view.warning.clone().map(|w| note(&theme, w)))
                    .child(note(
                        &theme,
                        "Either platform is enough. A missing one does not block the other; \
                         after installing tools, check again.",
                    ))
                    .child(
                        widgets::text_action(
                            &theme,
                            ActionTone::Filled,
                            if pending {
                                "Checking…"
                            } else {
                                "Check again"
                            },
                        )
                        .id("simulators-check-again")
                        .self_start()
                        .role(gpui::Role::Button)
                        .when(!pending && enabled, |el| {
                            el.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx)))
                        }),
                    )
                    .into_any_element()
            }
            Step::Agents => div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(heading(&theme, "Allow agent access"))
                .child(switch_row(
                    "simulators-agent-switch",
                    view.settings.agent_access,
                    "Allow agents to use simulators",
                    "Let agents list simulators, open one in their session’s side pane, take \
                     screenshots and power them off. They drive apps with xcrun simctl and adb.",
                    pending || !enabled,
                    |this, on, cx| this.configure(serde_json::json!({ "agentAccess": on }), cx),
                    cx,
                ))
                .child(note(
                    &theme,
                    "Leave this off to keep using simulators yourself without giving agents \
                     access. You can change it here any time.",
                ))
                .into_any_element(),
        };

        let back = (step != Step::Hub).then(|| {
            widgets::text_action(&theme, ActionTone::Quiet, "Back")
                .id("simulators-setup-back")
                .role(gpui::Role::Button)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.step = Step::ALL[step.index() - 1];
                    cx.notify();
                }))
        });
        let can_continue = ready && !pending;
        let next_label = if step == Step::Agents {
            "Done"
        } else {
            "Continue"
        };
        let next = widgets::text_action(&theme, ActionTone::Solid, next_label)
            .id("simulators-setup-next")
            .role(gpui::Role::Button)
            .when(!can_continue, |el| el.opacity(0.45))
            .when(can_continue, |el| {
                el.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if step == Step::Agents {
                        this.finish_setup(cx);
                    } else {
                        this.step = Step::ALL[step.index() + 1];
                        if this.step == Step::Platforms {
                            this.refresh(cx);
                        }
                        cx.notify();
                    }
                }))
            });

        div()
            .id("simulators-setup")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .p(px(16.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(heading(&theme, "Set up simulators"))
                    .child(note(
                        &theme,
                        "Review what runs on this computer before using iOS Simulators and \
                         Android Emulators here.",
                    ))
                    .child(steps),
            )
            .child(body)
            .children(self.error.clone().map(|e| {
                div()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.danger)
                    .child(SharedString::from(e))
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .children(back)
                    .child(next),
            )
            .into_any_element()
    }

    fn render_list(&mut self, view: &SimulatorsView, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let toolbar = crate::surface_chrome::toolbar(&theme)
            .child(
                icon(icons::SMARTPHONE)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(12.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child("Simulators"),
            )
            .when(view.settings.enabled, |el| {
                el.child(
                    tool_button(&theme, "simulators-refresh", icons::REFRESH, "Refresh")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx))),
                )
            })
            .child(
                tool_button(
                    &theme,
                    "simulators-setup-open",
                    icons::SETTINGS,
                    "Set up simulators",
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.setup_open = true;
                    this.step = Step::Hub;
                    cx.notify();
                })),
            );

        let body: AnyElement = if !view.settings.enabled {
            centered(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.0))
                    .child(note(
                        &theme,
                        "The device hub is off. Turn it on to use iOS Simulators and Android \
                         Emulators here.",
                    ))
                    .child(
                        widgets::text_action(&theme, ActionTone::Solid, "Turn on")
                            .id("simulators-turn-on")
                            .role(gpui::Role::Button)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.configure(serde_json::json!({ "enabled": true }), cx)
                            })),
                    ),
            )
        } else if view.hub != HubStatus::Ready && !view.listed {
            centered(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .children(self.hub_line(&theme, view))
                    .when(view.hub == HubStatus::Failed, |el| {
                        el.child(
                            widgets::text_action(&theme, ActionTone::Filled, "Try again")
                                .id("simulators-list-retry")
                                .self_start()
                                .role(gpui::Role::Button)
                                .on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx)),
                                ),
                        )
                    }),
            )
        } else {
            let mut sections = Vec::new();
            for platform in [SimulatorPlatform::Ios, SimulatorPlatform::Android] {
                let rows: Vec<&Simulator> = view
                    .simulators
                    .iter()
                    .filter(|s| s.platform == platform)
                    .collect();
                let mut section = div().flex().flex_col().gap(px(2.0)).child(
                    div()
                        .px(px(8.0))
                        .pb(px(4.0))
                        .text_size(crate::typography::ui_rems(11.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_muted)
                        .child(platform.label()),
                );
                if rows.is_empty() {
                    let (_, message) = platform_status(view, platform);
                    section = section.child(div().px(px(8.0)).child(note(&theme, message)));
                }
                for simulator in rows {
                    section = section.child(self.render_row(&theme, view, simulator, cx));
                }
                sections.push(section);
            }
            div()
                .id("simulators-list")
                .size_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(16.0))
                .p(px(8.0))
                .children(self.error.clone().map(|e| {
                    div()
                        .px(px(8.0))
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.danger)
                        .child(SharedString::from(e))
                }))
                .children(sections)
                .children(
                    view.warning
                        .clone()
                        .map(|w| div().px(px(8.0)).child(note(&theme, w))),
                )
                .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn render_row(
        &self,
        theme: &Theme,
        view: &SimulatorsView,
        simulator: &Simulator,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy =
            view.busy.contains(&simulator.id) || self.opening.as_deref() == Some(&simulator.id);
        let state = if busy {
            if simulator.booted {
                "Working…"
            } else {
                "Starting…"
            }
        } else if simulator.booted {
            "Running"
        } else {
            "Off"
        };
        let accent = theme.accent;
        let id = SharedString::from(format!("simulator-row-{}", simulator.id));
        let open = simulator.clone();
        let power = simulator.clone();
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!("Open {}", simulator.name)))
            .tab_index(0)
            .focus_visible(move |s| s.border_2().border_color(accent))
            .hover(|s| s.bg(crate::theme::wash(0.06)))
            .when(!busy, |el| {
                el.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.select(&open, cx)))
            })
            .child(
                icon(icons::SMARTPHONE)
                    .size(px(15.0))
                    .flex_none()
                    .text_color(if simulator.booted {
                        theme.success
                    } else {
                        theme.text_muted
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::typography::ui_rems(12.5))
                            .text_color(theme.text)
                            .child(SharedString::from(simulator.name.clone())),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::typography::ui_rems(11.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(format!(
                                "{} · {state}",
                                simulator.version
                            ))),
                    ),
            )
            .when(simulator.booted && !busy, |el| {
                el.child(
                    tool_button(theme, "simulator-row-power", icons::STOP, "Power off")
                        .id(SharedString::from(format!(
                            "simulator-power-{}",
                            simulator.id
                        )))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.shutdown(power.platform, power.id.clone(), cx)
                        })),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(theme.text_muted)
                    .child(if busy {
                        "…"
                    } else if simulator.booted {
                        "Open"
                    } else {
                        "Start"
                    }),
            )
            .into_any_element()
    }

    fn render_viewer(
        &mut self,
        selection: Selection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_stream(window, cx);
        let theme = Theme::of(cx).clone();
        let android = selection.platform == SimulatorPlatform::Android;
        let mut toolbar = crate::surface_chrome::toolbar(&theme)
            .child(
                tool_button(
                    &theme,
                    "simulator-back",
                    icons::ALT_ARROW_LEFT,
                    "All simulators",
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.back_to_list(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(12.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(SharedString::from(selection.name.clone())),
            );
        let button = |id, path, label, input: Input, cx: &mut Context<Self>| {
            tool_button(&theme, id, path, label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(input.clone())))
        };
        toolbar = toolbar.child(button(
            "simulator-home",
            icons::HOME,
            "Home",
            Input::Button(Button::Home),
            cx,
        ));
        if android {
            toolbar = toolbar
                .child(button(
                    "simulator-android-back",
                    icons::ARROW_LEFT,
                    "Back",
                    Input::Button(Button::Back),
                    cx,
                ))
                .child(button(
                    "simulator-recents",
                    icons::WIDGET,
                    "Recent apps",
                    Input::Button(Button::Recents),
                    cx,
                ));
        } else {
            toolbar = toolbar.child(button(
                "simulator-rotate",
                icons::RESTART,
                "Rotate",
                Input::Rotate,
                cx,
            ));
        }
        let shot = selection.clone();
        toolbar = toolbar.child(
            tool_button(&theme, "simulator-screenshot", icons::GALLERY, "Screenshot")
                .when(self.screenshot_task.is_some(), |el| el.opacity(0.45))
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.screenshot(&shot, cx)),
                ),
        );
        let power = selection.clone();
        toolbar = toolbar.child(
            tool_button(&theme, "simulator-power", icons::STOP, "Power off").on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.shutdown(power.platform, power.id.clone(), cx)
                },
            )),
        );

        let snapshot = self.stream.as_ref().map(|s| s.snapshot.clone());
        let frame = snapshot.as_ref().and_then(|s| s.frame.clone());
        let overlay: Option<String> = if let Some(error) = &self.error {
            Some(error.clone())
        } else if self.opening.is_some() {
            Some(format!("Starting {}…", selection.name))
        } else {
            match snapshot.as_ref().map(|s| &s.status) {
                Some(StreamStatus::Connecting(detail)) if frame.is_none() => {
                    Some(detail.clone().unwrap_or_else(|| "Connecting…".into()))
                }
                None => Some("Connecting…".into()),
                _ => None,
            }
        };
        let rect = self.screen_rect.clone();
        #[cfg(target_os = "macos")]
        let native = self.screen_layer.clone().filter(|_| self.presented);
        let occlusion = self.occlusion;
        let screen = gpui::canvas(
            move |bounds, _, _| {
                let fitted = frame.as_ref().map(|frame| {
                    let aspect = frame.width as f32 / frame.height.max(1) as f32;
                    let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let (w, h) = if bw / bh.max(1.0) > aspect {
                        (bh * aspect, bh)
                    } else {
                        (bw, bw / aspect.max(0.01))
                    };
                    Bounds::new(
                        gpui::point(
                            bounds.origin.x + px((bw - w) / 2.0),
                            bounds.origin.y + px((bh - h) / 2.0),
                        ),
                        gpui::size(px(w), px(h)),
                    )
                });
                rect.set(fitted);
                (fitted, frame)
            },
            move |_, (fitted, frame), window, _| {
                // The native layer shows only while this frame does, placed
                // within the pane's animated mask, short of the Files panel.
                #[cfg(target_os = "macos")]
                if let Some(layer) = native.clone() {
                    let placement = fitted
                        .filter(|_| {
                            frame
                                .as_ref()
                                .is_some_and(|f| matches!(f.pixels, stream::Pixels::Layer))
                        })
                        .map(|screen| {
                            let mut mask = window.content_mask().bounds;
                            let right = (window.viewport_size().width - occlusion).max(mask.left());
                            mask.size.width = mask.size.width.min(right - mask.left());
                            screen_layer::Placement { screen, mask }
                        });
                    window.on_present(move || layer.present(placement));
                }
                #[cfg(not(target_os = "macos"))]
                let _ = occlusion;
                if let (Some(fitted), Some(frame)) = (fitted, frame) {
                    match frame.pixels {
                        stream::Pixels::Image(image) => {
                            let _ = window.paint_image(
                                fitted,
                                gpui::Corners::all(px(10.0)),
                                image,
                                0,
                                false,
                            );
                        }
                        // GPUI's surface pass has no corner radius.
                        #[cfg(target_os = "macos")]
                        stream::Pixels::Surface(picture) => {
                            window.paint_surface(fitted, picture.0);
                        }
                        #[cfg(target_os = "macos")]
                        stream::Pixels::Layer => {}
                    }
                }
            },
        )
        .size_full();

        let input_hint = snapshot
            .as_ref()
            .filter(|s| s.frame.is_some() && !s.input)
            .map(|_| note(&theme, "Connecting input…"));

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(
                div()
                    .id("simulator-screen")
                    .track_focus(&self.focus)
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .p(px(12.0))
                    .cursor(gpui::CursorStyle::PointingHand)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_scroll_wheel(cx.listener(Self::on_scroll))
                    .on_key_down(cx.listener(Self::on_key_down))
                    .child(screen)
                    .children(overlay.map(|text| {
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .p(px(24.0))
                            .child(
                                div()
                                    .max_w(px(320.0))
                                    .text_center()
                                    .child(note(&theme, text)),
                            )
                    })),
            )
            .children(input_hint.map(|hint| div().px(px(12.0)).pb(px(8.0)).child(hint)))
            .into_any_element()
    }
}

impl Render for SimulatorsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.last_render = Instant::now();
        if !self.watching {
            self.watching = true;
            self.watch(cx);
        }
        let theme = Theme::of(cx).clone();
        let body = if self.unsupported {
            centered(note(
                &theme,
                "This engine has no simulator support. Update Halterio to use simulators.",
            ))
        } else if let Some(view) = self.view.clone() {
            if !view.settings.onboarding_completed || self.setup_open {
                self.hide_screen_layer();
                self.render_setup(&view, cx)
            } else if let Some(selection) = self.selected.clone() {
                self.render_viewer(selection, window, cx)
            } else {
                self.hide_screen_layer();
                self.render_list(&view, cx)
            }
        } else {
            centered(note(&theme, "Loading…"))
        };
        div().id("simulators-surface").size_full().child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    #[test]
    fn screenshots_are_named_as_simulator_names_them() {
        let at = chrono::Local
            .with_ymd_and_hms(2026, 10, 27, 11, 46, 0)
            .unwrap();
        assert_eq!(
            screenshot_file_name("iPhone 16", at),
            "Simulator Screenshot - iPhone 16 - 2026-10-27 at 11.46.00.png"
        );
        assert_eq!(
            screenshot_file_name("Pixel 9/API 35", at),
            "Simulator Screenshot - Pixel 9-API 35 - 2026-10-27 at 11.46.00.png"
        );
    }
}
