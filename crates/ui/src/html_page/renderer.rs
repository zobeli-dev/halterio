//! Turns a page into a picture (docs/design/inline-html.md §4.3): a fresh
//! view per render, one render at a time across the app, one deadline, and
//! the web process killed afterwards whatever happened, because a page can
//! start spinning after its picture is taken and freeing a view doesn't stop
//! it.
//!
//! Most of a render is waiting for a page to finish drawing, and a page that
//! finished at load never needed it. So a render pictures the page twice, and
//! when both match, later renders of that page skip the wait.

use super::PageTheme;
use crate::design::{
    BridgeMessage, DesignEvent, DesignView, SnapshotLimits, ViewPolicy, close_page_window,
    model::{self, ConsoleLevel, ConsoleMessage},
    page_host_ready,
};
use futures::FutureExt as _;
use gpui::{AnyWindowHandle, App, AppContext as _, AsyncApp, Entity, Task, Window};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// Load, settle and snapshot all fall under this. Past it the process dies.
const DEADLINE: Duration = Duration::from_secs(8);
/// A page that hasn't finished loading by then isn't going to be pictured.
const LOAD_TIMEOUT: Duration = Duration::from_secs(5);
/// What a page gets to draw its final state after load.
const SETTLE: Duration = Duration::from_millis(600);
/// How much later than the first look a page known to be still is pictured,
/// so one that only just made that look, on a less busy machine, makes this.
const STILL_MARGIN: Duration = Duration::from_millis(100);
/// The renderer's window goes this long after the last render.
const IDLE_CLOSE: Duration = Duration::from_secs(10);
/// A page's console entries kept for `html_preview`.
const MAX_CONSOLE: usize = 200;

pub struct RenderRequest {
    pub html: Arc<str>,
    /// CSS px.
    pub width: f32,
    /// The app window's scale.
    pub scale: f32,
    pub theme: PageTheme,
    /// Higher goes first: a row painted now over one waiting.
    pub priority: u8,
    /// An earlier render found this page [`RenderedPage::still`]: picture it
    /// as soon as it loads.
    pub still: bool,
}

pub struct RenderedPage {
    pub png: Vec<u8>,
    pub width_px: u32,
    pub height_px: u32,
    /// The whole page, in CSS px, uncut.
    pub content_height: f32,
    pub console: Vec<model::ConsoleMessage>,
    /// Once loaded, the page looked the same as it did a [`SETTLE`] later.
    pub still: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RenderError {
    TimedOut,
    Crashed,
    Unsupported,
    Failed(String),
}

type Rendered = Result<RenderedPage, RenderError>;

struct Queued {
    order: u64,
    request: RenderRequest,
    window: AnyWindowHandle,
    done: futures::channel::oneshot::Sender<Rendered>,
}

/// One render at a time, across the app.
#[derive(Default)]
pub struct PageRenderer {
    queue: Vec<Queued>,
    running: bool,
    next_order: u64,
    /// Closes the renderer's window; replaced by each render.
    idle: Option<Task<()>>,
}

impl gpui::Global for PageRenderer {}

impl PageRenderer {
    pub fn render(
        request: RenderRequest,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<RenderedPage, RenderError>> {
        if !ViewPolicy::pages_supported() || !page_host_ready() {
            return Task::ready(Err(RenderError::Unsupported));
        }
        let (done, answer) = futures::channel::oneshot::channel();
        let renderer = cx.default_global::<Self>();
        renderer.next_order += 1;
        let order = renderer.next_order;
        renderer.queue.push(Queued {
            order,
            request,
            window: window.window_handle(),
            done,
        });
        Self::next(cx);
        cx.background_spawn(async move {
            answer
                .await
                .unwrap_or_else(|_| Err(RenderError::Failed("The renderer stopped.".into())))
        })
    }

    /// Start the most wanted render, unless one is running.
    fn next(cx: &mut App) {
        let renderer = cx.default_global::<Self>();
        if renderer.running {
            return;
        }
        // Callers that went away don't need a process started for them.
        renderer.queue.retain(|queued| !queued.done.is_canceled());
        let index = next_index(
            renderer
                .queue
                .iter()
                .map(|queued| (queued.request.priority, queued.order)),
        );
        let Some(index) = index else {
            let idle = cx.spawn(async move |cx: &mut AsyncApp| {
                cx.background_executor().timer(IDLE_CLOSE).await;
                cx.update(|_| close_page_window());
            });
            cx.default_global::<Self>().idle = Some(idle);
            return;
        };
        let queued = renderer.queue.swap_remove(index);
        renderer.running = true;
        renderer.idle = None;
        cx.spawn(async move |cx: &mut AsyncApp| {
            let Queued {
                request,
                window,
                done,
                ..
            } = queued;
            let _ = done.send(render(request, window, cx).await);
            cx.update(|cx| {
                cx.default_global::<Self>().running = false;
                Self::next(cx);
            });
        })
        .detach();
    }
}

/// Highest priority first, then first come, of (priority, order).
fn next_index(queue: impl Iterator<Item = (u8, u64)>) -> Option<usize> {
    queue
        .enumerate()
        .min_by_key(|(_, (priority, order))| (std::cmp::Reverse(*priority), *order))
        .map(|(index, _)| index)
}

/// What the view reports while it renders.
#[derive(Default)]
struct Reports {
    console: Vec<ConsoleMessage>,
    settled: Option<futures::channel::oneshot::Sender<Result<f32, RenderError>>>,
}

impl Reports {
    fn settle(&mut self, result: Result<f32, RenderError>) {
        if let Some(settled) = self.settled.take() {
            let _ = settled.send(result);
        }
    }

    fn message(&mut self, message: &BridgeMessage) {
        match message {
            BridgeMessage::Settled(settled) => self.settle(Ok(settled.height as f32)),
            BridgeMessage::Console(console) if self.console.len() < MAX_CONSOLE => {
                self.console.push(console.clone());
            }
            BridgeMessage::Error(error) if self.console.len() < MAX_CONSOLE => {
                self.console.push(ConsoleMessage {
                    level: ConsoleLevel::Error,
                    message: error.message.clone(),
                    source: error.source.clone(),
                    line: error.line,
                });
            }
            _ => {}
        }
    }
}

/// One render, start to finish. The process is killed on every way out.
async fn render(request: RenderRequest, window: AnyWindowHandle, cx: &mut AsyncApp) -> Rendered {
    let width = sane(request.width, 800.0);
    let scale = sane(request.scale, 2.0).clamp(0.5, 4.0);
    let reports = Rc::new(RefCell::new(Reports::default()));
    let opened = window.update(cx, {
        let reports = reports.clone();
        let html = request.html.clone();
        let theme = request.theme.clone();
        move |_, window, cx| {
            let stage = (width, model::PAGE_STAGE_HEIGHT);
            let view = cx.new(|cx| DesignView::for_render(html, &theme, stage, scale, cx));
            let subscription = cx.subscribe(&view, move |view, event, cx| {
                let mut reports = reports.borrow_mut();
                match event {
                    DesignEvent::Message(message) => reports.message(message),
                    DesignEvent::Changed if view.read(cx).crashed() => {
                        reports.settle(Err(RenderError::Crashed));
                    }
                    _ => {}
                }
            });
            view.update(cx, |view, cx| view.attach(window, cx));
            (view, subscription)
        }
    });
    let (view, subscription) =
        opened.map_err(|_| RenderError::Failed("The window closed.".into()))?;
    #[cfg(feature = "html-page-fixture")]
    fixture_watch(&view, cx);
    let deadline = cx.background_executor().timer(DEADLINE);
    let result = {
        let work = picture(&view, &reports, request.still, cx).fuse();
        futures::pin_mut!(work);
        futures::select! {
            result = work => result,
            _ = deadline.fuse() => Err(RenderError::TimedOut),
        }
    };
    view.update(cx, |view, _| view.kill());
    drop(subscription);
    drop(view);
    let (png, content_height, still) = result?;
    let console = std::mem::take(&mut reports.borrow_mut().console);
    let (png, width_px, height_px) = cx
        .background_spawn(async move { cut(png, width, content_height) })
        .await
        .map_err(RenderError::Failed)?;
    Ok(RenderedPage {
        png,
        width_px,
        height_px,
        content_height,
        console,
        still,
    })
}

fn sane(value: f32, otherwise: f32) -> f32 {
    if value.is_finite() && value >= 1.0 {
        value.min(model::Viewport::MAX_WIDTH as f32)
    } else {
        otherwise
    }
}

/// Load, then the page's picture, with whether it's [`RenderedPage::still`].
/// Any step may never answer on a hostile page; [`render`]'s deadline covers
/// that.
async fn picture(
    view: &Entity<DesignView>,
    reports: &Rc<RefCell<Reports>>,
    still: bool,
    cx: &mut AsyncApp,
) -> Result<(Vec<u8>, f32, bool), RenderError> {
    let started = Instant::now();
    let loaded = view.update(cx, |view, cx| view.when_loaded(LOAD_TIMEOUT, cx));
    if let Err(error) = loaded.await {
        return Err(if view.read_with(cx, |view, _| view.crashed()) {
            RenderError::Crashed
        } else if started.elapsed() >= LOAD_TIMEOUT {
            RenderError::TimedOut
        } else {
            RenderError::Failed(error)
        });
    }
    if still {
        cx.background_executor().timer(STILL_MARGIN).await;
        let (png, height) = capture(view, reports, cx).await?;
        return Ok((png, height, true));
    }
    // The first look comes sooner than a later render's picture would, so
    // matching the last one is what makes skipping the wait safe. It's inside
    // the wait, so it adds nothing, and a look that fails only means no match.
    let settling = Instant::now();
    let early = capture(view, reports, cx).await.ok();
    cx.background_executor()
        .timer(SETTLE.saturating_sub(settling.elapsed()))
        .await;
    let (png, height) = capture(view, reports, cx).await?;
    let still = early.is_some_and(|(early, _)| early == png);
    Ok((png, height, still))
}

/// Have the page finish what it can, measure it and take its picture.
async fn capture(
    view: &Entity<DesignView>,
    reports: &Rc<RefCell<Reports>>,
    cx: &mut AsyncApp,
) -> Result<(Vec<u8>, f32), RenderError> {
    let (settled, height) = futures::channel::oneshot::channel();
    reports.borrow_mut().settled = Some(settled);
    // A crash before this had nobody to tell.
    if view.read_with(cx, |view, _| view.crashed()) {
        return Err(RenderError::Crashed);
    }
    view.update(cx, |view, _| view.run_in_world(model::PAGE_SETTLE_SCRIPT));
    let height = height
        .await
        .map_err(|_| RenderError::Failed("The page closed.".to_string()))??;
    let snapshot = view
        .update(cx, |view, cx| {
            view.snapshot_within(true, SnapshotLimits::FULL_PAGE, cx)
        })
        .await;
    match snapshot {
        Ok(snapshot) => Ok((snapshot.png, height)),
        Err(_) if view.read_with(cx, |view, _| view.crashed()) => Err(RenderError::Crashed),
        Err(error) => Err(RenderError::Failed(error)),
    }
}

/// Cut a snapshot to the page, at most [`model::PAGE_MAX_HEIGHT`] CSS px: a
/// short page is pictured at the stage's height, a tall one past the cut.
fn cut(png: Vec<u8>, css_width: f32, content_height: f32) -> Result<(Vec<u8>, u32, u32), String> {
    let (width, height) = model::png_dimensions(&png).ok_or("The snapshot isn't a PNG.")?;
    let scale = width as f32 / css_width.max(1.0);
    let keep = (content_height.min(model::PAGE_MAX_HEIGHT) * scale).ceil() as u32;
    let keep = keep.clamp(1, height);
    if keep == height {
        return Ok((png, width, height));
    }
    let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?
        .crop_imm(0, 0, width, keep);
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok((out.into_inner(), width, keep))
}

#[cfg(feature = "html-page-fixture")]
static FIXTURE_WEB_PROCESS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// The web process of the render running or last run, where the platform
/// says (the fixture proves the process dies).
#[cfg(feature = "html-page-fixture")]
pub fn fixture_last_web_process() -> Option<i64> {
    let pid = FIXTURE_WEB_PROCESS.load(std::sync::atomic::Ordering::Relaxed);
    (pid > 0).then_some(pid)
}

#[cfg(feature = "html-page-fixture")]
fn fixture_watch(view: &Entity<DesignView>, cx: &mut AsyncApp) {
    FIXTURE_WEB_PROCESS.store(0, std::sync::atomic::Ordering::Relaxed);
    let view = view.downgrade();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(pid) = view.read_with(cx, |view, _| view.fixture_web_process()) {
            if let Some(pid) = pid {
                FIXTURE_WEB_PROCESS.store(pid, std::sync::atomic::Ordering::Relaxed);
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([9, 9, 9]));
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn higher_priority_goes_first_then_first_come() {
        assert_eq!(next_index(std::iter::empty()), None);
        assert_eq!(
            next_index([(0, 1), (0, 2), (5, 3), (5, 4)].into_iter()),
            Some(2)
        );
        assert_eq!(next_index([(1, 9), (1, 3)].into_iter()), Some(1));
    }

    #[test]
    fn a_short_page_is_cut_to_its_content() {
        let (cut_png, width, height) = cut(png(200, 400), 100.0, 60.0).unwrap();
        assert_eq!((width, height), (200, 120));
        assert_eq!(model::png_dimensions(&cut_png), Some((200, 120)));
    }

    #[test]
    fn a_tall_page_is_cut_at_the_limit() {
        // 2×: 1,500 CSS px of snapshot, 3,000 of page.
        let (_, _, height) = cut(png(40, 3000), 20.0, 3000.0).unwrap();
        assert_eq!(height, 2400);
    }

    #[test]
    fn a_snapshot_is_never_grown_and_an_empty_page_keeps_a_pixel() {
        let (_, _, height) = cut(png(40, 100), 20.0, 800.0).unwrap();
        assert_eq!(height, 100);
        let (_, _, height) = cut(png(40, 100), 20.0, 0.0).unwrap();
        assert_eq!(height, 1);
        assert!(cut(b"GIF89a".to_vec(), 20.0, 10.0).is_err());
    }

    #[test]
    fn console_and_errors_are_kept_within_a_limit() {
        let mut reports = Reports::default();
        for _ in 0..MAX_CONSOLE + 5 {
            reports.message(&BridgeMessage::Error(model::ErrorMessage {
                message: "boom".into(),
                source: None,
                line: Some(3),
                stack: None,
            }));
        }
        assert_eq!(reports.console.len(), MAX_CONSOLE);
        assert_eq!(reports.console[0].level, ConsoleLevel::Error);
        assert_eq!(reports.console[0].line, Some(3));
    }
}
