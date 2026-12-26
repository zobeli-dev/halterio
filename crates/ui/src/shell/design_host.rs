//! Hosting agents' design requests (docs/design/design-canvas.md §5): the
//! shell subscribes to the engine's `WatchDesignRequests` once per engine
//! connection, opens designs (or the project canvas) for `design_open`, and renders them for
//! `design_screenshot`, answering with `DesignRespond`. `html_preview` comes
//! the same way, and renders through the row's renderer rather than a chat's
//! design (docs/design/inline-html.md §2).
//!
//! The broker is local-only, and the UI only ever talks to the engine on its
//! own device (the embedded one or the daemon over local IPC), so whichever
//! window holds the connection hosts. The broker sends each request to every
//! subscriber and keeps the first answer.
//!
//! A screenshot of a chat that isn't on screen (another chat is showing, the
//! pane is closed or hidden) uses that chat's own design view: it's attached
//! to the window but hidden, laid out at the requested viewport, and
//! `takeSnapshot` paints the page without it being visible.

use super::*;
use crate::design::{self, Viewport};
use halterio_engine::design::{DesignRequest, DesignResponse, PageConsoleEntry, RequestKind};
use std::collections::VecDeque;
use std::time::Instant;

/// How long a screenshot waits for the page to load.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", windows)),
    allow(dead_code)
)]
const LOAD_TIMEOUT: Duration = Duration::from_secs(15);
/// The whole capture, counted from the request's arrival and kept under the
/// engine's 20 s wait so the agent hears why it failed rather than a
/// timeout. A request still queued when it runs out is dropped unanswered.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(18);
/// A capture needs at least this much of its budget left to start.
const MIN_CAPTURE_TIME: Duration = Duration::from_secs(2);
/// After `loaded`, a moment for late layout (web fonts, first paint).
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", windows)),
    allow(dead_code)
)]
const SETTLE: Duration = Duration::from_millis(250);
/// Request ids remembered to answer each request once.
const SEEN_REQUESTS: usize = 64;

pub(super) const NO_DESIGN: &str = "No design is open for this chat; pass a path.";

#[derive(Default)]
pub(super) struct DesignHost {
    /// The connection `watch_task` streams from.
    engine: Option<crate::state::EngineHandle>,
    watch_task: Option<Task<()>>,
    /// The shell's window, for creating design views that aren't on screen.
    pub(super) window: Option<gpui::AnyWindowHandle>,
    /// Screenshots run one at a time, in order, each with when it arrived.
    queue: VecDeque<(DesignRequest, Instant)>,
    busy: bool,
    seen: VecDeque<String>,
}

impl Shell {
    /// Follow the engine connection: subscribe to its design requests when
    /// one attaches (or replaces the last), stop when it goes.
    pub(super) fn sync_design_host(&mut self, cx: &mut Context<Self>) {
        // Only an attached connection (`Ready`): an engine handle alone (a
        // test's fake engine, a connection still being set up) isn't one.
        let engine = {
            let state = self.state.read(cx);
            matches!(state.connection, ConnectionStatus::Ready)
                .then(|| state.engine().cloned())
                .flatten()
        };
        let host = &mut self.design.host;
        match (&engine, &host.engine) {
            (Some(engine), Some(watched)) if engine.same_connection(watched) => return,
            (None, None) => return,
            _ => {}
        }
        host.watch_task = None;
        host.engine = engine.clone();
        let Some(engine) = engine else {
            return;
        };
        host.watch_task = Some(cx.spawn(async move |this, cx| {
            let mut retry = 1;
            loop {
                match engine
                    .client()
                    .subscribe_checked(methods::WATCH_DESIGN_REQUESTS, serde_json::json!({}))
                    .await
                {
                    Ok(mut stream) => {
                        while let Some(value) = stream.recv().await {
                            retry = 1;
                            let request = match serde_json::from_value::<DesignRequest>(value) {
                                Ok(request) => request,
                                Err(error) => {
                                    tracing::debug!(%error, "design request dropped");
                                    continue;
                                }
                            };
                            if this
                                .update(cx, |this, cx| this.on_design_request(request, cx))
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                    // An engine without the design broker.
                    Err(halterio_rpc::RpcError::UnknownMethod(_)) => return,
                    Err(error) => tracing::debug!(%error, "design requests unavailable"),
                }
                cx.background_executor()
                    .timer(Duration::from_secs(retry))
                    .await;
                retry = (retry * 2).min(15);
            }
        }));
    }

    fn on_design_request(&mut self, request: DesignRequest, cx: &mut Context<Self>) {
        let host = &mut self.design.host;
        if host.seen.contains(&request.request_id) {
            return;
        }
        if host.seen.len() >= SEEN_REQUESTS {
            host.seen.pop_front();
        }
        host.seen.push_back(request.request_id.clone());
        match request.kind {
            // `DesignOpen` doesn't wait for an answer.
            RequestKind::Open => {
                let viewport = wire_viewport(&request);
                self.open_design(&request.chat_id, request.path.as_deref(), viewport, cx);
                // `design_open {canvas: true}`: the project canvas; otherwise
                // the page the agent named.
                let canvas = request.canvas == Some(true);
                if canvas || request.path.is_some() {
                    self.set_design_canvas_mode(&request.chat_id, canvas, cx);
                }
            }
            RequestKind::Screenshot | RequestKind::HtmlPreview => {
                self.design.host.queue.push_back((request, Instant::now()));
                self.pump_design_captures(cx);
            }
        }
    }

    fn pump_design_captures(&mut self, cx: &mut Context<Self>) {
        if self.design.host.busy {
            return;
        }
        // The engine stopped waiting for requests that queued too long
        // behind others: skip them (no capture, no Design tab forced open).
        let (request, deadline) = loop {
            let Some((request, arrived)) = self.design.host.queue.pop_front() else {
                return;
            };
            let deadline = arrived + CAPTURE_TIMEOUT;
            if capture_budget(deadline, Instant::now()).is_some() {
                break (request, deadline);
            }
            tracing::debug!(request = %request.request_id, "design screenshot expired in the queue");
        };
        self.design.host.busy = true;
        let capture = self.capture_design(request, deadline, cx);
        cx.spawn(async move |this, cx| {
            let response = capture.await;
            let engine = this
                .update(cx, |this, cx| {
                    this.design.host.busy = false;
                    this.pump_design_captures(cx);
                    this.state.read(cx).engine().cloned()
                })
                .ok()
                .flatten();
            let Some(engine) = engine else {
                return;
            };
            let params = match serde_json::to_value(&response) {
                Ok(params) => params,
                Err(error) => {
                    tracing::warn!(%error, "design response not encodable");
                    return;
                }
            };
            if let Err(error) = engine.client().call(methods::DESIGN_RESPOND, params).await {
                tracing::debug!(%error, "design response failed");
            }
        })
        .detach();
    }

    /// Render a screenshot request's design and answer it: one response,
    /// an image or the reason there isn't one.
    /// `deadline` bounds the whole capture (the engine's wait, less a
    /// margin).
    pub(super) fn capture_design(
        &mut self,
        request: DesignRequest,
        deadline: Instant,
        cx: &mut Context<Self>,
    ) -> Task<DesignResponse> {
        let id = request.request_id.clone();
        if request.kind == RequestKind::HtmlPreview {
            return self.capture_html_preview(request, deadline, cx);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = (cx, deadline);
            Task::ready(failure(id, design::UNSUPPORTED_NOTE.into()))
        }
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            let chat = request.chat_id.clone();
            if !design::model::valid_chat_id(&chat) {
                return Task::ready(failure(id, "This chat can’t show designs.".into()));
            }
            let viewport = wire_viewport(&request);
            let full_page = request.full_page.unwrap_or(false);
            let open = self
                .design_view(&chat)
                .and_then(|view| view.read(cx).path().map(str::to_owned));
            let Some(path) = request.path.clone().or(open) else {
                return Task::ready(failure(id, NO_DESIGN.into()));
            };
            let Some(budget) = capture_budget(deadline, Instant::now()) else {
                return Task::ready(failure(id, "Rendering the design took too long.".into()));
            };
            // What's left after the settle and the snapshot itself.
            let load_timeout =
                LOAD_TIMEOUT.min(budget.saturating_sub(SETTLE + MIN_CAPTURE_TIME / 2));
            // Like design_open: the chat's pane shows the Design surface (on
            // screen if it's the current chat; remembered for it otherwise).
            self.show_design_tab(&chat, cx);
            let view = self.ensure_design_chat(&chat, cx);
            // Always from the file as it is now: the agent may have written
            // it a moment ago, ahead of live reload.
            view.update(cx, |view, cx| {
                // Reload only if the page shows that file now; after a link
                // to another page (or a file that isn't a design), open it.
                if view.current_path() == Some(path.as_str()) && view.error().is_none() {
                    if let Some(viewport) = viewport {
                        view.set_viewport(viewport, cx);
                    }
                    view.reload(cx);
                } else {
                    view.open(&path, viewport, cx);
                }
            });
            let window = self.design.host.window;
            let capture = cx.spawn(
                async move |_, cx| -> Result<design::DesignSnapshot, String> {
                    let window = window.ok_or("The Halterio window isn’t ready yet.")?;
                    let viewport = view.read_with(cx, |view, _| view.viewport());
                    // A view that has never been on screen gets its page now.
                    cx.update_window(window, |_, window, cx| {
                        view.update(cx, |view, cx| {
                            view.attach(window, cx);
                            view.stage_offscreen(viewport);
                        })
                    })
                    .map_err(|_| "The Halterio window closed.".to_string())?;
                    view.update(cx, |view, cx| view.when_loaded(load_timeout, cx))
                        .await?;
                    cx.background_executor().timer(SETTLE).await;
                    // The user may have switched chats meanwhile.
                    view.update(cx, |view, _| view.stage_offscreen(viewport));
                    view.update(cx, |view, cx| view.snapshot(full_page, cx))
                        .await
                },
            );
            let timeout = cx.background_executor().timer(budget);
            cx.background_spawn(async move {
                use futures::FutureExt as _;
                let result = futures::select! {
                    result = capture.fuse() => result,
                    _ = timeout.fuse() => Err("Rendering the design took too long.".into()),
                };
                match result {
                    Ok(snapshot) => {
                        use base64::Engine as _;
                        DesignResponse {
                            request_id: id,
                            ok: true,
                            mime: Some("image/png".into()),
                            base64: Some(
                                base64::engine::general_purpose::STANDARD.encode(&snapshot.png),
                            ),
                            width: Some(snapshot.width),
                            height: Some(snapshot.height),
                            ..Default::default()
                        }
                    }
                    Err(error) => failure(id, error),
                }
            })
        }
    }

    /// Render an agent's page and nothing else: no tab opens, and the view
    /// and its process go when the picture is taken. The page is already
    /// final; the MCP server checked it (§2).
    fn capture_html_preview(
        &mut self,
        request: DesignRequest,
        deadline: Instant,
        cx: &mut Context<Self>,
    ) -> Task<DesignResponse> {
        let id = request.request_id.clone();
        let Some(html) = request.html else {
            return Task::ready(failure(id, "The preview has no page.".into()));
        };
        if !crate::html_frame::pages_available() {
            return Task::ready(failure(id, crate::html_frame::unsupported_note().into()));
        }
        let Some(window) = self.design.host.window else {
            return Task::ready(failure(id, "The Halterio window isn’t ready yet.".into()));
        };
        let Some(budget) = capture_budget(deadline, Instant::now()) else {
            return Task::ready(failure(id, "Rendering the page took too long.".into()));
        };
        let width = request
            .width
            .map_or_else(|| self.transcript.read(cx).page_width(), |width| width as f32);
        let theme = preview_theme(request.appearance.as_deref(), cx);
        let timeout = cx.background_executor().timer(budget);
        cx.spawn(async move |_, cx| {
            use crate::html_page::{PageRenderer, RenderRequest};
            use base64::Engine as _;
            use futures::FutureExt as _;
            let rendered = cx.update_window(window, |_, window, cx| {
                let scale = window.scale_factor();
                let request = RenderRequest {
                    html: html.into(),
                    width,
                    scale,
                    theme,
                    priority: crate::html_frame::PRIORITY_PREVIEW,
                    still: false,
                };
                PageRenderer::render(request, window, cx)
            });
            let Ok(rendered) = rendered else {
                return failure(id, "The Halterio window closed.".into());
            };
            let page = futures::select! {
                page = rendered.fuse() => page,
                _ = timeout.fuse() => return failure(id, "Rendering the page took too long.".into()),
            };
            match page {
                Ok(page) => DesignResponse {
                    request_id: id,
                    ok: true,
                    mime: Some("image/png".into()),
                    base64: Some(base64::engine::general_purpose::STANDARD.encode(&page.png)),
                    width: Some(page.width_px),
                    height: Some(page.height_px),
                    content_height: Some(page.content_height),
                    console: Some(page.console.iter().map(console_entry).collect()),
                    ..Default::default()
                },
                Err(error) => failure(id, super::page_pane::preview_error(error)),
            }
        })
    }
}

/// The theme a preview asked for, or the app's.
fn preview_theme(appearance: Option<&str>, cx: &mut App) -> crate::html_page::PageTheme {
    use crate::theme::Appearance;
    let wanted = match appearance {
        Some("light") => Appearance::Light,
        Some("dark") => Appearance::Dark,
        _ => return crate::html_frame::page_theme(cx),
    };
    if Theme::of(cx).appearance == wanted {
        return crate::html_frame::page_theme(cx);
    }
    crate::html_page::PageTheme::from_theme(&crate::appearance::theme_for(wanted, cx))
}

fn console_entry(message: &design::model::ConsoleMessage) -> PageConsoleEntry {
    use design::model::ConsoleLevel;
    PageConsoleEntry {
        level: match message.level {
            ConsoleLevel::Log => "log",
            ConsoleLevel::Info => "info",
            ConsoleLevel::Warn => "warn",
            ConsoleLevel::Error => "error",
            ConsoleLevel::Debug => "debug",
        }
        .into(),
        message: message.message.clone(),
        source: message.source.clone(),
        line: message.line,
    }
}

/// The time a capture has left before `deadline`, if it's enough to try.
fn capture_budget(deadline: Instant, now: Instant) -> Option<Duration> {
    deadline
        .checked_duration_since(now)
        .filter(|left| *left >= MIN_CAPTURE_TIME)
}

fn failure(request_id: String, error: String) -> DesignResponse {
    DesignResponse {
        request_id,
        ok: false,
        error: Some(error),
        ..Default::default()
    }
}

/// The engine's viewport (validated there) as the view's.
fn wire_viewport(request: &DesignRequest) -> Option<Viewport> {
    let value = serde_json::to_value(request.viewport?).ok()?;
    Viewport::from_wire(&value)
}

#[cfg(feature = "design-fixture")]
impl Shell {
    /// Handle a request as if it came from `WatchDesignRequests`, returning
    /// the response instead of sending it (the fixture has no engine).
    pub fn fixture_design_request(
        &mut self,
        request: serde_json::Value,
        cx: &mut Context<Self>,
    ) -> Task<Option<serde_json::Value>> {
        let request: DesignRequest = match serde_json::from_value(request) {
            Ok(request) => request,
            Err(error) => {
                eprintln!("invalid fixture request: {error}");
                return Task::ready(None);
            }
        };
        match request.kind {
            RequestKind::Open => {
                self.on_design_request(request, cx);
                Task::ready(None)
            }
            RequestKind::Screenshot | RequestKind::HtmlPreview => {
                let capture = self.capture_design(request, Instant::now() + CAPTURE_TIMEOUT, cx);
                cx.background_spawn(async move { serde_json::to_value(capture.await).ok() })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(value: serde_json::Value) -> DesignRequest {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn wire_viewports_map_to_the_views() {
        let preset = request(serde_json::json!({
            "requestId": "r", "chatId": "c", "kind": "screenshot", "viewport": "mobile"
        }));
        assert_eq!(wire_viewport(&preset), Some(Viewport::Mobile));
        let width = request(serde_json::json!({
            "requestId": "r", "chatId": "c", "kind": "open", "path": "designs/a.html",
            "viewport": 1280
        }));
        assert_eq!(wire_viewport(&width), Some(Viewport::Width(1280)));
        let desktop = request(serde_json::json!({
            "requestId": "r", "chatId": "c", "kind": "screenshot", "viewport": "1440"
        }));
        assert_eq!(wire_viewport(&desktop), Some(Viewport::Desktop));
        let none = request(serde_json::json!({
            "requestId": "r", "chatId": "c", "kind": "screenshot"
        }));
        assert_eq!(wire_viewport(&none), None);
    }

    #[test]
    fn captures_need_time_left_before_the_engine_gives_up() {
        let now = Instant::now();
        let deadline = now + CAPTURE_TIMEOUT;
        assert_eq!(capture_budget(deadline, now), Some(CAPTURE_TIMEOUT));
        assert_eq!(
            capture_budget(deadline, now + Duration::from_secs(10)),
            Some(Duration::from_secs(8))
        );
        // Queued past the budget (or nearly): dropped.
        assert_eq!(
            capture_budget(deadline, now + Duration::from_secs(17)),
            None
        );
        assert_eq!(
            capture_budget(deadline, now + Duration::from_secs(30)),
            None
        );
    }

    #[test]
    fn failures_carry_only_the_error() {
        let value = serde_json::to_value(failure("r1".into(), NO_DESIGN.into())).unwrap();
        assert_eq!(
            value,
            serde_json::json!({ "requestId": "r1", "ok": false, "error": NO_DESIGN })
        );
    }
}
