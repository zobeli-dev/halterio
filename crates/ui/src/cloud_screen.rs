//! A Cloud computer's screen in a session's side pane: its whole Linux
//! desktop, or only its browser, live (docs/design/cloud-computer.md,
//! "Watching the screen").
//!
//! The machine's host plays the screen in a page of its own (Boat: WebRTC,
//! 1920x1080 at 60 fps). The edge asks for that page with the provider key
//! and hands back a URL that carries a short-lived secret
//! (`CloudComputerScreen`); this surface loads it in the browser pane's
//! native web view, embedded, and draws everything around it: the toolbar,
//! and what shows while there is no stream.
//!
//! Rules it keeps:
//! - Looking never starts a machine. A stopped computer shows a Start
//!   button; the stream comes up by itself when something else starts it
//!   (a message to a session on it).
//! - A page is asked for only when the surface is on screen, and one asks
//!   once: the edge restarts the computer's idle window per page, so an open
//!   pane never keeps a machine up.
//! - A hidden surface drops its stream after [`HIDDEN_GRACE`] and picks it
//!   up again when shown. Only one window can play a stream at a time, so
//!   two sessions on one computer share a surface (`shell/cloud_screen_pane`).
//! - The URL is never shown, stored or logged. "Open in your browser"
//!   opens the web app's page for the computer instead
//!   (`app.halterio.com/computers/<id>/<view>`), which asks for its own.
//! - "Open in a new window" plays it in a Halterio window of its own
//!   ([`CloudScreenWindow`]); the pane waits until that window closes, then
//!   shows it again.

mod link_bar;

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    Pixels, Render, SharedString, Subscription, Task, TitlebarOptions, Window, WindowBounds,
    WindowHandle, WindowOptions, div, prelude::*, px, size,
};
use halterio_proto::{CloudComputer, CloudComputerScreen, CloudComputers, ScreenView};
use halterio_rpc::methods;

use crate::browser::model::Presentation;
use crate::browser::{BrowserContext, BrowserEvent, BrowserSurface};
use crate::state::AppState;
use crate::theme::Theme;
use crate::{icons, surface_chrome};

/// A hidden surface keeps its stream this long, so a glance at another tab
/// doesn't reconnect.
pub(crate) const HIDDEN_GRACE: Duration = Duration::from_secs(30);
/// How often a computer that is starting is read again.
const POLL: Duration = Duration::from_secs(3);
/// How long a start is waited for: a resume, the installer and the engine.
const START_TIMEOUT: Duration = Duration::from_secs(180);

/// The web app, where "Open in your browser" goes.
const WEB_APP_URL: &str = "https://app.halterio.com";
/// The staging web app, for an app on the staging edge.
const STAGING_WEB_APP_URL: &str = "https://halterio-app-staging.up.railway.app";

/// The web app that goes with `edge_url`: staging for a staging edge.
/// `HALTERIO_WEB_APP_URL` (`custom`) overrides it.
fn web_app_url(custom: Option<&str>, edge_url: Option<&str>) -> String {
    if let Some(custom) = custom.map(|url| url.trim().trim_end_matches('/'))
        && !custom.is_empty()
    {
        return custom.to_owned();
    }
    match edge_url {
        Some(edge) if edge.contains("staging") => STAGING_WEB_APP_URL.to_owned(),
        _ => WEB_APP_URL.to_owned(),
    }
}

/// The web app's page that plays `view` of Cloud computer `computer_id`: a
/// Halterio address with no secret in it, so it can be reloaded and kept.
/// The page asks the edge for the stream itself, signed in.
fn screen_page_url(base: &str, computer_id: &str, view: ScreenView) -> String {
    let id: String = computer_id
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect();
    let view = match view {
        ScreenView::Desktop => "desktop",
        ScreenView::Browser => "browser",
    };
    format!("{base}/computers/{id}/{view}")
}

/// The stream's picture: Boat plays 1920x1080.
const STREAM_ASPECT: f32 = 16.0 / 9.0;

/// The largest box of the stream's shape that fits `room`, in whole pixels.
/// The page fills exactly that, so its own letterbox bars (the host's color,
/// not the app's) never show; what is left over is the pane's background.
fn fit_stage(room: gpui::Size<Pixels>) -> gpui::Size<Pixels> {
    let (width, height) = (f32::from(room.width), f32::from(room.height));
    if width <= 0.0 || height <= 0.0 {
        return gpui::size(px(0.0), px(0.0));
    }
    let (width, height) = if width / height > STREAM_ASPECT {
        (height * STREAM_ASPECT, height)
    } else {
        (width, width / STREAM_ASPECT)
    };
    gpui::size(px(width.floor()), px(height.floor()))
}

/// The stream plays inside the pane. Linux's browser pane paints pages from
/// pictures of an offscreen view, which can't carry 60 fps video, so there
/// the stream opens in the person's own browser.
pub fn embeds() -> bool {
    cfg!(any(target_os = "macos", windows))
}

/// "desktop" or "browser", for sentences.
fn noun(view: ScreenView) -> &'static str {
    match view {
        ScreenView::Desktop => "desktop",
        ScreenView::Browser => "browser",
    }
}

/// The tab's name.
pub fn tab_title(view: ScreenView) -> &'static str {
    match view {
        ScreenView::Desktop => "Cloud desktop",
        ScreenView::Browser => "Cloud browser",
    }
}

pub fn tab_icon(view: ScreenView) -> &'static str {
    match view {
        ScreenView::Desktop => icons::MONITOR,
        ScreenView::Browser => icons::GLOBE,
    }
}

/// Where the surface stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// No stream, and nothing asked for: before the first show, and after a
    /// hidden surface dropped its stream. Showing it connects.
    Paused,
    /// Reading where the computer stands.
    Checking,
    /// The computer isn't running.
    Stopped,
    /// It is starting: asked for here, or by something else.
    Starting,
    /// The page is being asked for, or is loading.
    Connecting,
    /// The stream is on screen.
    Live,
    /// The computer is up and the stream plays somewhere else (see
    /// [`Elsewhere`]): always the person's browser where [`embeds`] is false.
    Elsewhere,
    Failed(SharedString),
}

impl Phase {
    fn busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Starting | Self::Connecting)
    }
}

/// Where the stream plays while the surface is [`Phase::Elsewhere`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Elsewhere {
    /// The web app's page in the person's browser.
    #[default]
    Browser,
    /// A Halterio window of its own.
    Window,
}

/// What to do about a computer in the state the edge reports.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// It runs: ask for the page of computer `id`.
    Show(String),
    /// Start computer `id`.
    Start(String),
    /// A lifecycle step is in flight: read again shortly.
    Wait,
    Stopped,
    Fail(String),
}

/// `may_start`: the person asked for it to start. `started`: this surface
/// already did.
fn next_step(computer: Option<&CloudComputer>, may_start: bool, started: bool) -> Step {
    let Some(computer) = computer else {
        return Step::Fail("This Cloud computer isn’t on your account any more.".into());
    };
    match computer.state.as_str() {
        "ready" => Step::Show(computer.id.clone()),
        "stopped" | "error" if may_start && !started => Step::Start(computer.id.clone()),
        "stopped" => Step::Stopped,
        "error" => Step::Fail(match &computer.error {
            Some(error) => format!("{} didn’t start: {error}", computer.name),
            None => format!("{} didn’t start. Try again in a minute.", computer.name),
        }),
        // Going to sleep: nothing to wait for unless a start is wanted next.
        "stopping" if !may_start => Step::Stopped,
        "deleting" => Step::Fail(format!("{} is being deleted.", computer.name)),
        _ => Step::Wait,
    }
}

/// One request to bring the stream up.
#[derive(Debug, Clone, Copy, Default)]
struct Ask {
    /// Start the computer if it is stopped: only ever a click.
    start: bool,
    /// Play it in the person's browser instead of the pane: open the web
    /// app's page for the computer.
    external: bool,
    /// A click, so the stream may take the keyboard. Otherwise the focus
    /// stays where the person is typing.
    by_user: bool,
}

#[derive(Debug, Clone)]
pub enum CloudScreenEvent {
    /// The title, the phase or the page changed.
    Changed,
    /// The tab's own close shortcut, pressed inside the stream.
    Close,
    /// The browser's stream didn't come up: show the desktop, which has a
    /// browser too.
    OpenDesktop,
}

pub struct CloudScreen {
    state: Entity<AppState>,
    device_id: String,
    view: ScreenView,
    phase: Phase,
    browser: Entity<BrowserSurface>,
    /// The pane shows this surface.
    presented: bool,
    /// What the page would be given, were it live.
    presentation: Presentation,
    /// The computer's link was up at the last look.
    awake: bool,
    /// The check, start and connect in flight; replaced to cancel.
    run: Option<Task<()>>,
    /// Drops the stream of a hidden surface.
    sleep: Option<Task<()>>,
    /// The room under the toolbar, as last laid out.
    room: std::rc::Rc<std::cell::Cell<gpui::Size<Pixels>>>,
    focus: FocusHandle,
    /// Where the stream plays while [`Phase::Elsewhere`].
    elsewhere: Elsewhere,
    /// This surface is the one in a window of its own.
    windowed: bool,
    /// The window of its own this pane's stream moved to, while open.
    popout: Option<WindowHandle<CloudScreenWindow>>,
    /// Brings the stream back when that window closes.
    popout_watch: Option<Subscription>,
    /// The browser view's "open a link" field.
    link: link_bar::LinkBar,
    _subs: [Subscription; 2],
}

impl EventEmitter<CloudScreenEvent> for CloudScreen {}

impl Focusable for CloudScreen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CloudScreen {
    pub fn new(
        state: Entity<AppState>,
        device_id: String,
        view: ScreenView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // No profile: the stream keeps nothing, and shares no cookies with
        // the person's browser tabs.
        let browser = cx.new(|cx| {
            let mut browser = BrowserSurface::new(BrowserContext::default(), true, window, cx);
            browser.embed();
            browser
        });
        let page = cx.subscribe(&browser, |this, _, event, cx| match event {
            BrowserEvent::Changed => this.on_page_changed(cx),
            BrowserEvent::Close => cx.emit(CloudScreenEvent::Close),
            BrowserEvent::NewTab(_)
            | BrowserEvent::Comment(_)
            | BrowserEvent::CloudBrowser(_) => {}
        });
        let awake = state.read(cx).cloud_computer_awake(&device_id);
        let watch = cx.observe_in(&state, window, |this, _, window, cx| {
            this.on_state_changed(window, cx)
        });
        Self {
            state,
            device_id,
            view,
            phase: Phase::Paused,
            browser,
            presented: false,
            presentation: Presentation::Hidden,
            awake,
            run: None,
            sleep: None,
            room: Default::default(),
            focus: cx.focus_handle(),
            elsewhere: Elsewhere::default(),
            windowed: false,
            popout: None,
            popout_watch: None,
            link: link_bar::LinkBar::new(cx),
            _subs: [page, watch],
        }
    }

    /// Where the stream plays while the phase is [`Phase::Elsewhere`].
    pub fn elsewhere(&self) -> Elsewhere {
        self.elsewhere
    }

    /// Play the stream in a Halterio window of its own. This surface waits,
    /// and shows it again when that window closes.
    fn open_in_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.popout {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                return;
            }
            self.popout = None;
        }
        let state = self.state.clone();
        let device = self.device_id.clone();
        let view = self.view;
        let title = format!("{} \u{2014} {}", tab_title(view), self.name(cx));
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            // The stream's shape under the toolbar.
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1280.0), px(762.0)),
                cx,
            ))),
            window_min_size: Some(size(px(480.0), px(320.0))),
            window_background: Theme::of(cx).window_background_appearance(),
            app_id: Some("halterio".into()),
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            window.set_rem_size(px(crate::typography::font_size(cx).pixels()));
            crate::appearance::observe_window(window, cx).detach();
            cx.new(|cx| CloudScreenWindow::new(state, device, view, window, cx))
        });
        let handle = match opened {
            Ok(handle) => handle,
            Err(error) => {
                tracing::warn!(%error, "couldn't open a window for the Cloud computer's screen");
                return;
            }
        };
        // Only one window can play it: let go of it here.
        self.run = None;
        self.drop_stream(cx);
        self.elsewhere = Elsewhere::Window;
        self.popout = Some(handle);
        self.popout_watch = handle.entity(cx).ok().map(|root| {
            cx.observe_release_in(&root, window, |this, _, window, cx| {
                this.popout = None;
                if this.phase != Phase::Elsewhere || this.elsewhere != Elsewhere::Window {
                    return;
                }
                if this.presented {
                    this.connect(Ask::default(), window, cx);
                } else {
                    this.set_phase(Phase::Paused, cx);
                }
            })
        });
        self.set_phase(Phase::Elsewhere, cx);
    }

    /// Close the window of its own, if the stream plays there: its stream
    /// ends now, before another one is asked for.
    fn close_popout(&mut self, cx: &mut Context<Self>) {
        self.popout_watch = None;
        if let Some(handle) = self.popout.take() {
            handle
                .update(cx, |root, window, cx| {
                    root.screen.update(cx, |screen, cx| screen.close(cx));
                    window.remove_window();
                })
                .ok();
        }
    }

    pub fn view(&self) -> ScreenView {
        self.view
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// The tab shows a spinner.
    pub fn busy(&self) -> bool {
        self.phase.busy()
    }

    /// The native page is on screen, over anything GPUI paints there.
    pub fn shows_native_page(&self) -> bool {
        self.presented && self.phase == Phase::Live
    }

    /// The computer's name, as its device is listed.
    fn name(&self, cx: &App) -> SharedString {
        self.state
            .read(cx)
            .cloud_computer_devices
            .get(&self.device_id)
            .cloned()
            .unwrap_or_else(|| "Cloud computer".into())
            .into()
    }

    fn set_phase(&mut self, phase: Phase, cx: &mut Context<Self>) {
        if self.phase != phase {
            self.phase = phase;
            self.apply_presentation(cx);
            self.send_queued_link(cx);
            cx.emit(CloudScreenEvent::Changed);
            cx.notify();
        }
    }

    fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.drop_stream(cx);
        self.set_phase(Phase::Failed(message.into()), cx);
    }

    /// Close the page: the stream ends, and its secret goes with it.
    fn drop_stream(&mut self, cx: &mut Context<Self>) {
        self.sleep = None;
        self.browser.update(cx, |browser, cx| browser.close(cx));
    }

    /// The page is only ever visible while its stream is live: until then
    /// the native view would cover the state this surface draws.
    fn apply_presentation(&mut self, cx: &mut Context<Self>) {
        let presentation = if self.phase == Phase::Live {
            self.presentation
        } else {
            Presentation::Hidden
        };
        self.browser
            .update(cx, |browser, cx| browser.set_presentation(presentation, cx));
    }

    /// Follow the pane: whether this surface is the one on screen, and how
    /// its native page sits in the window (as the browser tabs are told).
    pub fn set_presented(
        &mut self,
        shown: bool,
        dragging: bool,
        resize_inset: Pixels,
        occlusion: Pixels,
        keymap: &crate::settings::KeymapConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.presentation = crate::browser::model::presentation(shown, dragging);
        self.browser.update(cx, |browser, cx| {
            #[cfg(target_os = "macos")]
            browser.set_resize_inset(resize_inset, cx);
            #[cfg(any(target_os = "macos", windows))]
            browser.set_right_occlusion(occlusion, cx);
            browser.set_shortcuts(keymap);
        });
        #[cfg(not(target_os = "macos"))]
        let _ = resize_inset;
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = occlusion;
        if shown != self.presented {
            self.presented = shown;
            if shown {
                self.sleep = None;
                // Also when it was stopped at the last look and has come up
                // since, while nobody was looking.
                if self.phase == Phase::Paused || (self.phase == Phase::Stopped && self.awake) {
                    self.connect(Ask::default(), window, cx);
                }
            } else if matches!(self.phase, Phase::Live | Phase::Connecting) {
                self.sleep = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(HIDDEN_GRACE).await;
                    this.update(cx, |this, cx| this.pause(cx)).ok();
                }));
            }
        }
        self.apply_presentation(cx);
    }

    /// The last tab showing this surface closed: end the stream.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.run = None;
        self.presented = false;
        self.drop_stream(cx);
        self.phase = Phase::Paused;
    }

    /// The surface stayed hidden: let go of the stream until it shows again.
    fn pause(&mut self, cx: &mut Context<Self>) {
        if self.presented {
            return;
        }
        self.run = None;
        self.drop_stream(cx);
        self.set_phase(Phase::Paused, cx);
    }

    /// The computer's link came up or went down.
    fn on_state_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let awake = self.state.read(cx).cloud_computer_awake(&self.device_id);
        if awake == self.awake {
            return;
        }
        self.awake = awake;
        match (awake, &self.phase) {
            // Something started it (a message to a session on it): show it.
            (true, Phase::Stopped) if self.presented => self.connect(Ask::default(), window, cx),
            // The link dropped under a stream. A stopped computer's stream
            // is over; a network blip leaves it playing.
            (false, Phase::Live | Phase::Connecting) => self.verify(cx),
            _ => {}
        }
    }

    /// The stream may have ended with its computer: read where it stands,
    /// and say so if it no longer runs.
    fn verify(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let device = self.device_id.clone();
        cx.spawn(async move |this, cx| {
            let Ok(list) = engine
                .client()
                .call_as::<CloudComputers>(methods::CLOUD_COMPUTERS, serde_json::json!({}))
                .await
            else {
                return;
            };
            let computer = list
                .computers
                .iter()
                .find(|c| c.device_id.as_deref() == Some(device.as_str()));
            let step = next_step(computer, false, false);
            this.update(cx, |this, cx| {
                if !matches!(this.phase, Phase::Live | Phase::Connecting) {
                    return;
                }
                match step {
                    Step::Show(_) | Step::Start(_) | Step::Wait => {}
                    Step::Stopped => {
                        this.run = None;
                        this.drop_stream(cx);
                        this.set_phase(Phase::Stopped, cx);
                    }
                    Step::Fail(message) => {
                        this.run = None;
                        this.fail(message, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Bring the stream up: find the computer, wait for (or, when asked,
    /// start) it, ask for the page and load it.
    fn connect(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.fail(message, cx);
            return;
        };
        self.close_popout(cx);
        self.drop_stream(cx);
        self.set_phase(
            if ask.start {
                Phase::Starting
            } else {
                Phase::Checking
            },
            cx,
        );
        let device = self.device_id.clone();
        let view = self.view;
        let theme = if Theme::of(cx).appearance.is_dark() {
            "dark"
        } else {
            "light"
        };
        let what = format!("show the Cloud computer’s {}", noun(view));
        self.run = Some(cx.spawn_in(window, async move |this, cx| {
            let client = engine.client();
            let deadline = Instant::now() + START_TIMEOUT;
            let mut started = false;
            let id = loop {
                let list = match client
                    .call_as::<CloudComputers>(methods::CLOUD_COMPUTERS, serde_json::json!({}))
                    .await
                {
                    Ok(list) => list,
                    Err(error) => {
                        let message = crate::user_error::rpc(&what, &error);
                        this.update(cx, |this, cx| this.fail(message, cx)).ok();
                        return;
                    }
                };
                let computer = list
                    .computers
                    .iter()
                    .find(|c| c.device_id.as_deref() == Some(device.as_str()));
                let name =
                    computer.map_or_else(|| "The Cloud computer".to_owned(), |c| c.name.clone());
                match next_step(computer, ask.start, started) {
                    Step::Show(id) => break id,
                    Step::Start(id) => {
                        started = true;
                        this.update(cx, |this, cx| this.set_phase(Phase::Starting, cx))
                            .ok();
                        if let Err(error) = client
                            .call(
                                methods::CLOUD_COMPUTER_START,
                                serde_json::json!({ "id": id }),
                            )
                            .await
                        {
                            let message =
                                crate::user_error::rpc("start the Cloud computer", &error);
                            this.update(cx, |this, cx| this.fail(message, cx)).ok();
                            return;
                        }
                    }
                    Step::Wait => {
                        this.update(cx, |this, cx| this.set_phase(Phase::Starting, cx))
                            .ok();
                    }
                    Step::Stopped => {
                        this.update(cx, |this, cx| this.set_phase(Phase::Stopped, cx))
                            .ok();
                        return;
                    }
                    Step::Fail(message) => {
                        this.update(cx, |this, cx| this.fail(message, cx)).ok();
                        return;
                    }
                }
                if Instant::now() >= deadline {
                    let message = format!("{name} didn’t start in time. Try again in a minute.");
                    this.update(cx, |this, cx| this.fail(message, cx)).ok();
                    return;
                }
                cx.background_executor().timer(POLL).await;
            };
            // Where the stream can't play in the pane it waits for a click:
            // a page is asked for when it is about to be opened.
            let external = ask.external || !embeds();
            let wanted = this
                .update(cx, |this, cx| {
                    this.link.set_computer(&id);
                    if ask.external {
                        // The web app's page asks for its own stream.
                        let base = web_app_url(
                            std::env::var("HALTERIO_WEB_APP_URL").ok().as_deref(),
                            this.state.read(cx).edge_url(),
                        );
                        cx.open_url(&screen_page_url(&base, &id, view));
                        this.elsewhere = Elsewhere::Browser;
                        this.set_phase(Phase::Elsewhere, cx);
                        false
                    } else if external {
                        this.elsewhere = Elsewhere::Browser;
                        this.set_phase(Phase::Elsewhere, cx);
                        false
                    } else if !external && !this.presented {
                        // Hidden since the ask: no page for a pane nobody sees.
                        this.set_phase(Phase::Paused, cx);
                        false
                    } else {
                        this.set_phase(Phase::Connecting, cx);
                        true
                    }
                })
                .unwrap_or(false);
            if !wanted {
                return;
            }
            let screen = match client
                .call_as::<CloudComputerScreen>(
                    methods::CLOUD_COMPUTER_SCREEN,
                    serde_json::json!({ "id": id, "view": view, "theme": theme }),
                )
                .await
            {
                Ok(screen) => screen,
                Err(error) => {
                    let message = crate::user_error::rpc(&what, &error);
                    this.update(cx, |this, cx| this.fail(message, cx)).ok();
                    return;
                }
            };
            this.update_in(cx, |this, window, cx| {
                // Loading a page takes the keyboard; give it back unless the
                // person asked for the stream just now.
                let focused = (!ask.by_user).then(|| window.focused(cx)).flatten();
                this.browser
                    .update(cx, |browser, cx| browser.navigate(&screen.url, window, cx));
                if let Some(focused) = focused {
                    window.focus(&focused, cx);
                }
                this.on_page_changed(cx);
            })
            .ok();
        }));
    }

    /// The page moved on: it is up, or it failed to load.
    fn on_page_changed(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Connecting | Phase::Live) {
            return;
        }
        let (error, ready) = {
            let browser = self.browser.read(cx);
            (browser.page.error.clone(), browser.page_ready())
        };
        if let Some(error) = error {
            self.fail(error, cx);
        } else if ready && self.phase == Phase::Connecting {
            self.set_phase(Phase::Live, cx);
        }
    }

    fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.connect(
            Ask {
                by_user: true,
                ..Ask::default()
            },
            window,
            cx,
        );
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.connect(
            Ask {
                start: true,
                by_user: true,
                ..Ask::default()
            },
            window,
            cx,
        );
    }

    fn open_in_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.connect(
            Ask {
                external: true,
                by_user: true,
                ..Ask::default()
            },
            window,
            cx,
        );
    }

    /// Put the surface in `phase` without an engine, for fixtures and tests.
    #[cfg(any(test, feature = "cloud-screen-fixture"))]
    pub fn fixture_set_phase(&mut self, phase: Phase, cx: &mut Context<Self>) {
        self.run = None;
        self.set_phase(phase, cx);
    }

    /// Say where an [`Phase::Elsewhere`] stream plays, for fixtures.
    #[cfg(feature = "cloud-screen-fixture")]
    pub fn fixture_set_elsewhere(&mut self, elsewhere: Elsewhere, cx: &mut Context<Self>) {
        self.elsewhere = elsewhere;
        cx.notify();
    }

    /// Load `url` as the stream, as a page from the edge would be.
    #[cfg(feature = "cloud-screen-fixture")]
    pub fn fixture_play(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.run = None;
        self.presented = true;
        self.set_phase(Phase::Connecting, cx);
        self.browser
            .update(cx, |browser, cx| browser.navigate(url, window, cx));
        self.on_page_changed(cx);
    }
}

impl CloudScreen {
    fn render_toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = self.name(cx);
        let status = match &self.phase {
            Phase::Live => Some(crate::settings::widgets::badge_active(theme, "Live")),
            Phase::Starting => Some(crate::settings::widgets::badge(theme, "Starting\u{2026}")),
            Phase::Checking | Phase::Connecting => {
                Some(crate::settings::widgets::badge(theme, "Connecting\u{2026}"))
            }
            Phase::Stopped => Some(crate::settings::widgets::badge(theme, "Stopped")),
            Phase::Paused | Phase::Elsewhere | Phase::Failed(_) => None,
        };
        // Stopped has its own Start button; a reconnect there would only
        // read the same state again.
        let can_reconnect = embeds() && !self.phase.busy() && self.phase != Phase::Stopped;
        let can_open = matches!(self.phase, Phase::Live | Phase::Elsewhere);
        // Already in a window of its own: the button there brings it forward.
        let can_window = matches!(self.phase, Phase::Live | Phase::Elsewhere);
        let button = |id: &'static str, label: &'static str, glyph: &'static str, enabled: bool| {
            crate::files::toolbar_button(id, label)
                .when(!enabled, |el| el.cursor_default().opacity(0.35))
                .child(
                    icons::icon(glyph)
                        .size(px(surface_chrome::ICON_SIZE))
                        .text_color(theme.text_muted),
                )
        };
        surface_chrome::toolbar(theme)
            .child(
                icons::icon(tab_icon(self.view))
                    .size(px(surface_chrome::ICON_SIZE))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    // The browser's link field takes the room there is.
                    .when(self.view == ScreenView::Desktop, |el| el.flex_1())
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(crate::typography::ui_rems(12.5))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(match self.view {
                                ScreenView::Desktop => "Desktop",
                                ScreenView::Browser => "Browser",
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_muted)
                            .child(name),
                    ),
            )
            .children(self.render_link_field(theme, cx))
            .children(status)
            .when(embeds(), |bar| {
                bar.child(
                    button(
                        "cloud-screen-reconnect",
                        "Reconnect",
                        icons::REFRESH,
                        can_reconnect,
                    )
                    .when(can_reconnect, |el| {
                        el.on_click(cx.listener(|this, _, window, cx| this.reconnect(window, cx)))
                    }),
                )
            })
            .when(embeds() && !self.windowed, |bar| {
                bar.child(
                    button(
                        "cloud-screen-window",
                        "Open in a new window",
                        icons::POPUP,
                        can_window,
                    )
                    .when(can_window, |el| {
                        el.on_click(
                            cx.listener(|this, _, window, cx| this.open_in_window(window, cx)),
                        )
                    }),
                )
            })
            .child(
                button(
                    "cloud-screen-external",
                    "Open in your browser",
                    icons::ARROW_UP_RIGHT,
                    can_open,
                )
                .when(can_open, |el| {
                    el.on_click(cx.listener(|this, _, window, cx| this.open_in_browser(window, cx)))
                }),
            )
            .into_any_element()
    }

    /// What shows while there is no stream: one mark, one line, what to do.
    fn render_state(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = self.name(cx);
        let what = noun(self.view);
        enum Mark {
            Spinner,
            Icon(&'static str),
        }
        type Act = fn(&mut CloudScreen, &mut Window, &mut Context<CloudScreen>);
        // The desktop has a browser too, when the browser's own stream fails.
        // In a window of its own there is no pane to open the desktop in.
        let fallback = matches!(self.phase, Phase::Failed(_))
            && self.view == ScreenView::Browser
            && !self.windowed;
        let (mark, title, note, action): (
            Mark,
            String,
            Option<String>,
            Option<(&'static str, Act)>,
        ) = match &self.phase {
            Phase::Paused | Phase::Checking => (
                Mark::Spinner,
                format!("Connecting to {name}\u{2026}"),
                None,
                None,
            ),
            Phase::Connecting | Phase::Live => (
                Mark::Spinner,
                format!("Opening the {what}\u{2026}"),
                Some("The first time after a start, this can take a minute.".into()),
                None,
            ),
            Phase::Starting => (
                Mark::Spinner,
                format!("Starting {name}\u{2026}"),
                Some("This takes a few seconds.".into()),
                None,
            ),
            Phase::Stopped => (
                Mark::Icon(icons::MOON),
                format!("{name} is stopped"),
                Some(format!(
                    "Start it to see its {what}. It also starts when you send a message \
                         to a session on it."
                )),
                Some(("Start", CloudScreen::start as Act)),
            ),
            Phase::Elsewhere if embeds() && self.elsewhere == Elsewhere::Window => (
                Mark::Icon(icons::POPUP),
                format!("The {what} is open in its own window"),
                Some("Only one window can play it at a time.".into()),
                Some(("Show it here", CloudScreen::reconnect as Act)),
            ),
            Phase::Elsewhere if embeds() => (
                Mark::Icon(icons::ARROW_UP_RIGHT),
                format!("The {what} is open in your browser"),
                Some("Only one window can play it at a time.".into()),
                Some(("Show it here", CloudScreen::reconnect as Act)),
            ),
            Phase::Elsewhere => (
                Mark::Icon(tab_icon(self.view)),
                format!("{name} is running"),
                Some(format!(
                    "Its {what} opens in your browser: Halterio can’t play it in this \
                         window on Linux yet."
                )),
                Some(("Open in your browser", CloudScreen::open_in_browser as Act)),
            ),
            Phase::Failed(message) => (
                Mark::Icon(icons::CLOUD),
                format!("The {what} isn’t showing"),
                Some(message.to_string()),
                Some(("Try again", CloudScreen::reconnect as Act)),
            ),
        };
        let mark = match mark {
            Mark::Spinner => {
                crate::loaders::ring_spinner("cloud-screen-spinner", 20.0, theme.text_muted)
                    .into_any_element()
            }
            Mark::Icon(path) => div()
                .size(px(40.0))
                .rounded_full()
                .bg(theme.wash(0.06))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    icons::icon(path)
                        .size(px(18.0))
                        .text_color(theme.text_muted),
                )
                .into_any_element(),
        };
        let accent = theme.accent;
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.0))
            .child(
                div()
                    .max_w(px(300.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_center()
                    .child(mark)
                    .child(
                        div()
                            .mt(px(14.0))
                            .text_size(crate::typography::ui_rems(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(SharedString::from(title)),
                    )
                    .children(note.map(|note| {
                        div()
                            .mt(px(6.0))
                            .text_size(crate::typography::ui_rems(12.0))
                            .line_height(crate::typography::ui_rems(17.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(note))
                    }))
                    .children(action.map(|(label, act)| {
                        crate::popover::btn_primary(theme, label)
                            .id("cloud-screen-action")
                            .debug_selector(|| "cloud-screen-action".into())
                            .mt(px(16.0))
                            .role(gpui::Role::Button)
                            .aria_label(label)
                            .tab_index(0)
                            .focus_visible(move |s| s.border_2().border_color(accent))
                            .on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
                    }))
                    .when(fallback, |el| {
                        el.child(
                            crate::settings::widgets::ghost_action(theme)
                                .id("cloud-screen-desktop")
                                .mt(px(8.0))
                                .role(gpui::Role::Button)
                                .aria_label("Open the desktop instead")
                                .tab_index(0)
                                .focus_visible(move |s| s.border_2().border_color(accent))
                                .cursor_pointer()
                                .child("Open the desktop instead")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(CloudScreenEvent::OpenDesktop)
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for CloudScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let live = self.phase == Phase::Live;
        let toolbar = self.render_toolbar(&theme, cx);
        let body = if live {
            let stage = fit_stage(self.room.get());
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .flex_none()
                        .w(stage.width)
                        .h(stage.height)
                        .child(self.browser.clone()),
                )
                .into_any_element()
        } else {
            self.render_state(&theme, cx)
        };
        // Measured every frame, so the stage is right on the stream's first.
        let room = self.room.clone();
        let entity = cx.entity_id();
        let probe = gpui::canvas(
            move |bounds, window, _| {
                if room.get() != bounds.size {
                    room.set(bounds.size);
                    window.on_next_frame(move |_, cx| cx.notify(entity));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        div()
            .id("cloud-screen")
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            // The stream's page has nothing to reload: a reload is a new page.
            .on_action(cx.listener(|this, _: &crate::browser::Reload, window, cx| {
                if embeds() && !this.phase.busy() {
                    this.reconnect(window, cx);
                }
            }))
            .child(toolbar)
            .children(self.render_link_problem(&theme))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(probe)
                    .child(body),
            )
    }
}

/// A Cloud computer's screen in a Halterio window of its own: the same
/// surface as the pane's, always on screen while the window is open.
pub struct CloudScreenWindow {
    screen: Entity<CloudScreen>,
    _subs: [Subscription; 1],
}

impl CloudScreenWindow {
    fn new(
        state: Entity<AppState>,
        device_id: String,
        view: ScreenView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let screen = cx.new(|cx| {
            let mut screen = CloudScreen::new(state, device_id, view, window, cx);
            screen.windowed = true;
            screen
        });
        let events = cx.subscribe_in(&screen, window, |_, _, event, window, _| {
            // ⌘W inside the stream closes the window, as it closes a tab.
            if let CloudScreenEvent::Close = event {
                window.remove_window();
            }
        });
        let keymap = crate::settings::current(cx).keymap;
        screen.update(cx, |screen, cx| {
            screen.presented = true;
            screen.set_presented(true, false, px(0.0), px(0.0), &keymap, window, cx);
            // Opened by a click: the stream may take the keyboard.
            screen.reconnect(window, cx);
        });
        window.on_window_should_close(cx, {
            let screen = screen.downgrade();
            move |_, cx| {
                // The stream ends with the window, whatever still holds it.
                screen.update(cx, |screen, cx| screen.close(cx)).ok();
                true
            }
        });
        Self {
            screen,
            _subs: [events],
        }
    }
}

impl Render for CloudScreenWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(Theme::of(cx).bg)
            .child(self.screen.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_in_your_browser_is_a_halterio_address() {
        assert_eq!(
            screen_page_url(
                &web_app_url(None, Some("https://api.halterio.com")),
                "cc-079ab70d",
                ScreenView::Browser
            ),
            "https://app.halterio.com/computers/cc-079ab70d/browser"
        );
        assert_eq!(
            screen_page_url(
                &web_app_url(None, Some("https://api-staging.halterio.com")),
                "cc-1",
                ScreenView::Desktop
            ),
            "https://halterio-app-staging.up.railway.app/computers/cc-1/desktop"
        );
        assert_eq!(
            web_app_url(Some("http://localhost:5173/ "), None),
            "http://localhost:5173"
        );
        assert_eq!(web_app_url(Some(""), None), WEB_APP_URL);
        // An id is one path segment, whatever is in it.
        assert_eq!(
            screen_page_url("https://app.halterio.com", "a/b?c", ScreenView::Browser),
            "https://app.halterio.com/computers/a%2Fb%3Fc/browser"
        );
    }

    fn computer(state: &str) -> CloudComputer {
        CloudComputer {
            id: "cc-1".into(),
            name: "Cloud computer".into(),
            state: state.into(),
            device_id: Some("dev-cc".into()),
            ..CloudComputer::default()
        }
    }

    #[test]
    fn looking_never_starts_a_computer() {
        for state in ["stopped", "stopping"] {
            assert_eq!(
                next_step(Some(&computer(state)), false, false),
                Step::Stopped,
                "{state}"
            );
        }
        assert_eq!(
            next_step(Some(&computer("ready")), false, false),
            Step::Show("cc-1".into())
        );
        // Something else is bringing it up: wait for it.
        for state in ["provisioning", "starting", "updating"] {
            assert_eq!(
                next_step(Some(&computer(state)), false, false),
                Step::Wait,
                "{state}"
            );
        }
    }

    #[test]
    fn a_click_starts_it_once_and_then_waits() {
        let stopped = computer("stopped");
        assert_eq!(
            next_step(Some(&stopped), true, false),
            Step::Start("cc-1".into())
        );
        assert_eq!(
            next_step(Some(&computer("starting")), true, true),
            Step::Wait
        );
        // Still going down when Start was clicked: wait, then start.
        assert_eq!(
            next_step(Some(&computer("stopping")), true, false),
            Step::Wait
        );
        // A start that came back stopped isn't asked for again.
        assert_eq!(next_step(Some(&stopped), true, true), Step::Stopped);
        assert_eq!(
            next_step(Some(&computer("ready")), true, true),
            Step::Show("cc-1".into())
        );
    }

    #[test]
    fn a_computer_that_cannot_show_says_why() {
        assert_eq!(
            next_step(None, true, false),
            Step::Fail("This Cloud computer isn’t on your account any more.".into())
        );
        let mut failed = computer("error");
        assert_eq!(
            next_step(Some(&failed), true, false),
            Step::Start("cc-1".into())
        );
        failed.error = Some("Boat refused the start".into());
        assert_eq!(
            next_step(Some(&failed), true, true),
            Step::Fail("Cloud computer didn’t start: Boat refused the start".into())
        );
        assert_eq!(
            next_step(Some(&computer("deleting")), false, false),
            Step::Fail("Cloud computer is being deleted.".into())
        );
    }

    #[test]
    fn the_stage_keeps_the_streams_shape_inside_the_pane() {
        let fit = |w: f32, h: f32| {
            let stage = fit_stage(gpui::size(px(w), px(h)));
            (f32::from(stage.width), f32::from(stage.height))
        };
        // A side pane is tall: the width decides.
        assert_eq!(fit(640.0, 900.0), (640.0, 360.0));
        // An expanded pane can be wider than the picture: the height decides.
        assert_eq!(fit(1920.0, 540.0), (960.0, 540.0));
        assert_eq!(fit(1600.0, 900.0), (1600.0, 900.0));
        // Whole pixels, so the page isn't scaled twice.
        assert_eq!(fit(799.0, 900.0), (799.0, 449.0));
        assert_eq!(fit(0.0, 900.0), (0.0, 0.0));
    }

    #[test]
    fn tabs_are_named_for_what_they_show() {
        assert_eq!(tab_title(ScreenView::Desktop), "Cloud desktop");
        assert_eq!(tab_title(ScreenView::Browser), "Cloud browser");
        assert_ne!(tab_icon(ScreenView::Desktop), tab_icon(ScreenView::Browser));
    }
}
