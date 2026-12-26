//! An agent's page in the transcript (docs/design/inline-html.md §4.4). The
//! row holds a picture and never a web view, so scrolling past one costs what
//! an image costs. [`crate::html_page::PageRenderer`] makes the picture; a
//! click asks the shell for the live page (`shell/page_pane.rs`).
//!
//! The row trusts nothing in the doc part. `path` and `owner` come from a
//! peer's doc, so only a name an engine gives a page is read at all, reading
//! stops at the page limit, and a forged doc with many parts gets a few reads
//! at a time, one per file ([`page_text`], which the pane reads through too).
//!
//! Pictures follow `tool_images.rs`: a budget over CPU and GPU bytes that
//! spares painted rows, with pixels released through GPUI. It covers every
//! transcript in the app. An evicted picture keeps its shape, so scrolling
//! back doesn't move the list, and renders again from the cached text.
//!
//! A render that started finishes even if its row is gone, and its failure is
//! kept: a page that spins gets every core once, not each time it's visited.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::Future,
    io::Cursor,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Context, Entity, EntityId, EventEmitter, Hsla,
    InteractiveElement, IntoElement, MouseButton, ObjectFit, ParentElement, Pixels, Point, Render,
    RenderImage, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, Task,
    WeakEntity, Window, WindowId, canvas, div, img, linear_color_stop, linear_gradient, px,
};
use halterio_proto::HTML_PAGE_MAX_BYTES;
use halterio_rpc::methods;

#[cfg(not(test))]
use crate::design::page_host_ready;
use crate::{
    attachments::call_with_timeout,
    design::{SnapshotLimits, ViewPolicy, model},
    html_page::{PageRenderer, PageTheme, RenderError, RenderRequest, RenderedPage},
    state::EngineHandle,
    theme::Theme,
    tool_images::{Loader, is_remote_or_device_path, retained_bytes},
};

/// A row's height before it has a picture.
const PLACEHOLDER_HEIGHT: f32 = 240.0;
/// The shortest a page's card gets.
const MIN_HEIGHT: f32 = 48.0;
/// A new width renders this long after the width stops changing. A panel
/// animation sets a new width every frame, so this is the wait after it ends.
const RESIZE_SETTLE: Duration = Duration::from_millis(120);
/// Unpainted pictures may be dropped past this (CPU + GPU bytes), across every
/// transcript. With [`TEXT_BUDGET_BYTES`] it has to fit §4.8's idle budget.
const BUDGET_BYTES: usize = 48 * 1024 * 1024;
/// How long a row goes unpainted before it counts as off screen. It also
/// takes a waiting render out of the queue.
const STALE_AFTER: Duration = Duration::from_secs(2);
/// The text of recent pages, across chats, so a picture can come back
/// without reading the owner again.
const TEXT_BUDGET_BYTES: usize = 16 * 1024 * 1024;
/// A painted row reads an unreachable owner at most this often.
const READ_RETRY: Duration = Duration::from_secs(10);
/// A read that ran out of time took a slot for all of it, so it waits longer.
const READ_RETRY_STALLED: Duration = Duration::from_secs(60);
/// Reads at once, across the app: each can hold most of 10 MiB, and a forged
/// doc can ask for as many as it has parts.
const MAX_READS: usize = 3;
/// One read, however slowly its owner drips. 4 MiB is 93 calls: 9 s at 100 ms
/// a round trip.
const READ_DEADLINE: Duration = Duration::from_secs(60);
const READ_CHUNK_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_READ_CHUNKS: usize = 1_000;
/// How often a running read checks that someone still wants it.
const READ_WATCH: Duration = Duration::from_millis(500);
/// A 4 MiB page in base64. Reading stops here, whatever the file's size.
const MAX_PAGE_ENCODED: usize = HTML_PAGE_MAX_BYTES.div_ceil(3) * 4;
/// Pages remembered as not worth trying again.
const MAX_FAILED: usize = 1_024;
/// Pages remembered as needing no time to draw. Forgetting them only costs
/// the wait.
const MAX_STILL: usize = 1_024;
/// What's inside the card's 1 px border is rounded to meet it: a clip is
/// rectangular, and square corners poke past the border's curve.
const INNER_RADIUS: f32 = 9.0;
/// A stored page is `h_{uuid}-page.html` (`Uploads::store_html_page`).
const PAGE_PREFIX: &str = "h_";
const PAGE_SUFFIX: &str = "-page.html";

/// Before a row that shows something older, which is before nothing.
const PRIORITY_REFRESH: u8 = 1;
const PRIORITY_NEW: u8 = 2;
/// `html_preview`: an agent is waiting, against a deadline.
pub(crate) const PRIORITY_PREVIEW: u8 = 3;

const CARD_GROUP: &str = "html-frame";

/// A file on one device, as a doc part names it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PageRef {
    pub owner: String,
    pub path: String,
}

/// Why a page's file can't be used, whatever happens next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageRefused {
    NotAPage,
    TooLarge,
    NotText,
}

impl PageRefused {
    pub(crate) fn note(self) -> &'static str {
        match self {
            Self::NotAPage => "This isn’t a page file.",
            Self::TooLarge => "This page is over the 4 MiB limit.",
            Self::NotText => "This page isn’t UTF-8 text.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadError {
    Refused(PageRefused),
    Unreachable,
    /// The owner answers, but too slowly to finish.
    Stalled,
}

/// Lower-case, as `Uuid::to_string` writes one.
fn is_uuid(id: &str) -> bool {
    let mut groups = id.split('-');
    [8, 4, 4, 4, 12].iter().all(|length| {
        groups.next().is_some_and(|group| {
            group.len() == *length
                && group
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    }) && groups.next().is_none()
}

/// Stored pages are `h_{uuid}-page.html` in the uploads folder. The engine's
/// jail decides what can be read at all; this decides what may be run as a
/// page. The prefix alone wouldn't do: an upload is `{id8}-{name}` and a peer
/// picks both, so `h_abcdef-x-page.html` can be had. It can't be made to look
/// like this, because the ninth character of an upload's name is a `-`.
pub(crate) fn is_page_path(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.strip_suffix(PAGE_SUFFIX)
        .and_then(|stem| stem.strip_prefix(PAGE_PREFIX))
        .is_some_and(is_uuid)
        && !is_remote_or_device_path(path)
}

/// The bytes of a page, or why they aren't one. No mime check:
/// `ReadAttachmentChunk` reports pages as `application/octet-stream`.
fn accept_page(bytes: Vec<u8>) -> Result<Arc<str>, PageRefused> {
    if bytes.len() > HTML_PAGE_MAX_BYTES {
        return Err(PageRefused::TooLarge);
    }
    String::from_utf8(bytes)
        .map(Arc::from)
        .map_err(|_| PageRefused::NotText)
}

/// Why pages aren't running here, to go under the title of a tile.
pub(crate) fn unsupported_note() -> &'static str {
    if cfg!(target_os = "macos") {
        "Pages aren’t available on this version of macOS yet."
    } else {
        "Pages only show on macOS for now."
    }
}

/// Whether this build, on this machine, may run an agent's page at all. A
/// `false` is a tile, not an error: it's the normal state on Linux and Windows.
pub(crate) fn pages_available() -> bool {
    // `page_host_ready` asks WebKit, which a test's thread can't.
    #[cfg(test)]
    return tests::PAGES.get();
    #[cfg(not(test))]
    return ViewPolicy::pages_supported() && page_host_ready();
}

/// Say what [`pages_available`] answers on this test's thread.
#[cfg(test)]
pub(crate) fn set_pages_for_test(available: bool) {
    tests::PAGES.set(available);
}

/// Put a page's text where a read would, for a test with no engine.
#[cfg(test)]
pub(crate) fn remember_page_for_test(page: PageRef, text: &str, cx: &mut App) {
    cx.default_global::<PageStore>().remember(page, text.into());
}

type ReadAnswer = Result<Arc<str>, ReadError>;

/// A file being read, or waiting for a slot, and everyone who wants it.
struct PageRead {
    page: PageRef,
    engine: EngineHandle,
    target: Option<String>,
    waiting: Vec<futures::channel::oneshot::Sender<ReadAnswer>>,
    running: Option<Task<()>>,
}

impl PageRead {
    fn wanted(&self) -> bool {
        self.waiting.iter().any(|waiter| !waiter.is_canceled())
    }
}

/// A row's render, not yet handed to [`PageRenderer`].
struct QueuedRender {
    order: u64,
    page: PageRef,
    request: RenderRequest,
    render: Renderer,
    window: AnyWindowHandle,
    done: futures::channel::oneshot::Sender<Rendered>,
}

/// What's kept for pages across their rows, and across transcripts.
#[derive(Default)]
struct PageStore {
    texts: VecDeque<(PageRef, Arc<str>)>,
    text_bytes: usize,
    /// Pages that won't be tried again in this session, by any row, with when
    /// each was last asked about.
    failed: HashMap<PageRef, (Failure, u64)>,
    failed_stamp: u64,
    /// Pages found [`RenderedPage::still`] in this session.
    still: HashSet<PageRef>,
    theme: Option<(u32, u32, PageTheme)>,
    reads: Vec<PageRead>,
    /// Waiting rows' renders. One goes to the renderer at a time, so what's
    /// waiting can still be called off and what's running always finishes.
    renders: Vec<QueuedRender>,
    render_running: bool,
    render_order: u64,
    /// Every row in the app, for the picture budget.
    frames: Vec<WeakEntity<HtmlFrame>>,
    /// The last pass ended over the budget.
    over_budget: bool,
    /// One more pass, when there's a picture it could drop by then.
    budget_pass: Option<Task<()>>,
    /// Draws of each window: a row not in the latest isn't on screen.
    draws: HashMap<WindowId, u64>,
}

impl gpui::Global for PageStore {}

impl PageStore {
    fn text(&mut self, page: &PageRef) -> Option<Arc<str>> {
        let index = self.texts.iter().position(|(known, _)| known == page)?;
        let entry = self.texts.remove(index)?;
        let text = entry.1.clone();
        self.texts.push_back(entry);
        Some(text)
    }

    /// The newest text always stays, even past the budget.
    fn remember(&mut self, page: PageRef, text: Arc<str>) {
        if let Some(index) = self.texts.iter().position(|(known, _)| *known == page)
            && let Some((_, old)) = self.texts.remove(index)
        {
            self.text_bytes -= old.len();
        }
        self.text_bytes += text.len();
        self.texts.push_back((page, text));
        while self.text_bytes > TEXT_BUDGET_BYTES && self.texts.len() > 1 {
            if let Some((_, oldest)) = self.texts.pop_front() {
                self.text_bytes -= oldest.len();
            }
        }
    }

    fn failure(&mut self, page: &PageRef) -> Option<Failure> {
        self.failed_stamp += 1;
        let stamp = self.failed_stamp;
        let (failure, asked) = self.failed.get_mut(page)?;
        *asked = stamp;
        Some(*failure)
    }

    /// The least recently asked about goes first, past [`MAX_FAILED`].
    fn fail(&mut self, page: PageRef, failure: Failure) {
        self.failed_stamp += 1;
        self.failed.insert(page, (failure, self.failed_stamp));
        if self.failed.len() > MAX_FAILED
            && let Some(oldest) = self
                .failed
                .iter()
                .min_by_key(|(_, (_, asked))| *asked)
                .map(|(page, _)| page.clone())
        {
            self.failed.remove(&oldest);
        }
    }

    fn found_still(&mut self, page: PageRef) {
        if self.still.len() >= MAX_STILL {
            self.still.clear();
        }
        self.still.insert(page);
    }
}

/// The window is drawing. Called once a draw, by its root view.
pub(crate) fn window_drawn(window: &Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    let store = cx.default_global::<PageStore>();
    *store.draws.entry(id).or_default() += 1;
    // Rows may be going off screen now. A draw can't come from a pass, so
    // this can't feed itself.
    if store.over_budget {
        schedule_budget_pass(cx);
    }
}

/// The app's theme as pages see it, built once per change of the theme.
pub(crate) fn page_theme(cx: &mut App) -> PageTheme {
    let generation = crate::theme::style_generation();
    let fonts = crate::typography::generation(cx);
    if let Some((known, known_fonts, theme)) = &cx.default_global::<PageStore>().theme
        && *known == generation
        && *known_fonts == fonts
    {
        return theme.clone();
    }
    let theme = PageTheme::from_theme(Theme::of(cx));
    cx.default_global::<PageStore>().theme = Some((generation, fonts, theme.clone()));
    theme
}

/// A page's text, from the cache or read from its owner and checked. Nothing
/// else in the app reads a page, so nothing else can hand a renderer or a live
/// view something that isn't one.
///
/// Dropping the task gives the caller's interest up: a read nobody is waiting
/// for stops, and a page several rows want is read once.
pub(crate) fn page_text(page: PageRef, loader: Loader, cx: &mut App) -> Task<ReadAnswer> {
    if !is_page_path(&page.path) {
        return Task::ready(Err(ReadError::Refused(PageRefused::NotAPage)));
    }
    if let Some(text) = cx.default_global::<PageStore>().text(&page) {
        return Task::ready(Ok(text));
    }
    let Some(engine) = loader.engine else {
        return Task::ready(Err(ReadError::Unreachable));
    };
    let (waiter, answer) = futures::channel::oneshot::channel();
    let store = cx.default_global::<PageStore>();
    match store.reads.iter_mut().find(|read| read.page == page) {
        Some(read) => read.waiting.push(waiter),
        None => {
            let target = (loader.local_device.as_deref() != Some(page.owner.as_str()))
                .then(|| page.owner.clone());
            store.reads.push(PageRead {
                page,
                engine,
                target,
                waiting: vec![waiter],
                running: None,
            });
        }
    }
    next_reads(cx);
    cx.background_spawn(async move { answer.await.unwrap_or(Err(ReadError::Unreachable)) })
}

/// Start what the read slots have room for, oldest first. Reads nobody wants
/// any more go without starting.
fn next_reads(cx: &mut App) {
    let store = cx.default_global::<PageStore>();
    store
        .reads
        .retain(|read| read.running.is_some() || read.wanted());
    let running = store
        .reads
        .iter()
        .filter(|read| read.running.is_some())
        .count();
    let waiting: Vec<_> = store
        .reads
        .iter()
        .filter(|read| read.running.is_none())
        .take(MAX_READS.saturating_sub(running))
        .map(|read| (read.page.clone(), read.engine.clone(), read.target.clone()))
        .collect();
    for (page, engine, target) in waiting {
        let task = cx.spawn({
            let page = page.clone();
            async move |cx: &mut AsyncApp| {
                let answer = run_read(&engine, target.as_deref(), &page, cx).await;
                cx.update(|cx| finish_read(page, answer, cx));
            }
        });
        let store = cx.default_global::<PageStore>();
        if let Some(read) = store.reads.iter_mut().find(|read| read.page == page) {
            read.running = Some(task);
        }
    }
}

/// One read to its end: `None` when nobody was left waiting for it.
async fn run_read(
    engine: &EngineHandle,
    target: Option<&str>,
    page: &PageRef,
    cx: &mut AsyncApp,
) -> Option<ReadAnswer> {
    use futures::FutureExt as _;
    let executor = cx.background_executor().clone();
    let read = read_page_file(engine, &executor, target, &page.path).fuse();
    let deadline = executor.timer(READ_DEADLINE).fuse();
    futures::pin_mut!(read, deadline);
    loop {
        let watch = executor.timer(READ_WATCH).fuse();
        futures::pin_mut!(watch);
        futures::select! {
            answer = read => return Some(answer),
            _ = deadline => return Some(Err(ReadError::Stalled)),
            _ = watch => {}
        }
        let wanted = cx.update(|cx| {
            let store = cx.default_global::<PageStore>();
            store
                .reads
                .iter()
                .any(|read| read.page == *page && read.wanted())
        });
        if !wanted {
            return None;
        }
    }
}

/// `ReadAttachmentChunk` until the file ends or can't be a page. A page's read
/// is its own, because the general one takes 32 MiB of base64 before anyone
/// can look at the size.
async fn read_page_file(
    engine: &EngineHandle,
    executor: &gpui::BackgroundExecutor,
    target: Option<&str>,
    path: &str,
) -> ReadAnswer {
    let mut encoded = String::new();
    let mut offset = 0u64;
    for _ in 0..MAX_READ_CHUNKS {
        let mut params = serde_json::json!({ "path": path, "offset": offset });
        if let Some(target) = target {
            params["targetDeviceId"] = target.into();
        }
        let chunk = call_with_timeout(
            engine,
            executor,
            methods::READ_ATTACHMENT_CHUNK,
            params,
            READ_CHUNK_TIMEOUT,
        )
        .await
        .map_err(|_| ReadError::Unreachable)?;
        let data = chunk
            .get("data")
            .and_then(|data| data.as_str())
            .ok_or(ReadError::Unreachable)?;
        if encoded.len().saturating_add(data.len()) > MAX_PAGE_ENCODED {
            return Err(ReadError::Refused(PageRefused::TooLarge));
        }
        encoded.push_str(data);
        if chunk.get("done").and_then(|done| done.as_bool()) == Some(true) {
            return executor
                .spawn(async move {
                    use base64::Engine as _;
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(encoded.as_bytes())
                        .map_err(|_| PageRefused::NotText)?;
                    accept_page(bytes)
                })
                .await
                .map_err(ReadError::Refused);
        }
        let next = chunk
            .get("nextOffset")
            .and_then(|next| next.as_u64())
            .ok_or(ReadError::Unreachable)?;
        if next <= offset {
            return Err(ReadError::Unreachable);
        }
        offset = next;
    }
    Err(ReadError::Unreachable)
}

fn finish_read(page: PageRef, answer: Option<ReadAnswer>, cx: &mut App) {
    let store = cx.default_global::<PageStore>();
    let index = store.reads.iter().position(|read| read.page == page);
    let read = index.map(|index| store.reads.remove(index));
    if let Some(answer) = answer {
        match &answer {
            Ok(text) => store.remember(page, text.clone()),
            Err(ReadError::Refused(refused)) => store.fail(page, Failure::Refused(*refused)),
            Err(_) => {}
        }
        for waiter in read.into_iter().flat_map(|read| read.waiting) {
            waiter.send(answer.clone()).ok();
        }
    }
    next_reads(cx);
}

/// Hand `request` to the render queue. Dropping the answer before it runs
/// takes it out; once it runs it finishes, so its failure is known.
fn queue_render(
    page: PageRef,
    request: RenderRequest,
    render: Renderer,
    window: AnyWindowHandle,
    cx: &mut App,
) -> futures::channel::oneshot::Receiver<Rendered> {
    let (done, answer) = futures::channel::oneshot::channel();
    let store = cx.default_global::<PageStore>();
    store.render_order += 1;
    let order = store.render_order;
    store.renders.push(QueuedRender {
        order,
        page,
        request,
        render,
        window,
        done,
    });
    next_render(cx);
    answer
}

/// Give the renderer the most wanted render, unless it has one of ours. Rows
/// are served here rather than by its own queue because only here can a
/// waiting render be told from a running one, and only a running one has to
/// be seen through.
fn next_render(cx: &mut App) {
    let store = cx.default_global::<PageStore>();
    if store.render_running {
        return;
    }
    store.renders.retain(|queued| !queued.done.is_canceled());
    while let Some(index) = store
        .renders
        .iter()
        .enumerate()
        .max_by_key(|(_, queued)| (queued.request.priority, std::cmp::Reverse(queued.order)))
        .map(|(index, _)| index)
    {
        let queued = store.renders.swap_remove(index);
        // It failed for another row while this one waited.
        if store.failure(&queued.page).is_some() {
            queued
                .done
                .send(Err(RenderError::Failed("This page failed already.".into())))
                .ok();
            continue;
        }
        store.render_running = true;
        cx.spawn(async move |cx: &mut AsyncApp| run_render(queued, cx).await)
            .detach();
        return;
    }
}

async fn run_render(queued: QueuedRender, cx: &mut AsyncApp) {
    let QueuedRender {
        page,
        request,
        render,
        window,
        done,
        ..
    } = queued;
    let started = window.update(cx, |_, window, cx| render(request, window, cx));
    let rendered = match started {
        Ok(rendering) => Some(rendering.await),
        Err(_) => None,
    };
    // A window that closed says nothing about the page.
    let window_open = window.update(cx, |_, _, _| ()).is_ok();
    cx.update(|cx| {
        let store = cx.default_global::<PageStore>();
        store.render_running = false;
        match &rendered {
            Some(Ok(rendered)) if rendered.still => store.found_still(page),
            Some(Err(error)) if *error != RenderError::Unsupported && window_open => {
                store.fail(page, Failure::Unfinished);
            }
            _ => {}
        }
        next_render(cx);
    });
    if let Some(rendered) = rendered.filter(|_| window_open) {
        done.send(rendered).ok();
    }
}

/// `work`'s result, unless the row goes off screen first, which is how a row
/// that scrolled away gives up its place.
async fn while_on_screen<F: Future>(
    this: &WeakEntity<HtmlFrame>,
    work: F,
    cx: &mut AsyncApp,
) -> Option<F::Output> {
    use futures::FutureExt as _;
    let work = work.fuse();
    futures::pin_mut!(work);
    loop {
        let timer = cx.background_executor().timer(STALE_AFTER).fuse();
        futures::pin_mut!(timer);
        futures::select! {
            output = work => return Some(output),
            _ = timer => {}
        }
        let gone = this
            .update(cx, |this, cx| {
                this.off_screen(cx.background_executor().now(), cx)
            })
            .unwrap_or(true);
        if gone {
            return None;
        }
    }
}

/// One picture of a page. A key that changes means a new picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PictureKey {
    /// CSS px.
    width: u32,
    /// Hundredths.
    scale: u32,
    theme: u64,
}

impl PictureKey {
    fn new(width: f32, scale: f32, theme: u64) -> Self {
        Self {
            width: width.round().max(1.0) as u32,
            scale: (scale * 100.0).round() as u32,
            theme,
        }
    }

    fn only_wider_or_narrower_than(&self, other: &Self) -> bool {
        self.width != other.width && self.scale == other.scale && self.theme == other.theme
    }
}

/// What a row knows from a render, kept when the pixels go.
struct Picture {
    key: PictureKey,
    /// Width over height of the picture, whatever size it's drawn at.
    aspect: f32,
    /// The page runs past the picture.
    cut: bool,
    /// Rendered and there's nothing in it.
    empty: bool,
    /// `None` once evicted.
    image: Option<Arc<RenderImage>>,
}

/// Why a row stopped trying.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Refused(PageRefused),
    Unfinished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tile {
    Unsupported,
    Refused(PageRefused),
    Unreachable,
    /// Timed out, crashed or failed, and not tried again on its own.
    Unfinished,
}

/// What a frame paints.
#[derive(Clone)]
pub(crate) enum Shown {
    Placeholder,
    Picture {
        image: Arc<RenderImage>,
        aspect: f32,
        cut: bool,
    },
    /// An evicted picture: its height, until it renders again.
    Held {
        aspect: f32,
        cut: bool,
    },
    Empty,
    Tile(Tile),
}

/// A row of the transcript asks for these; see [`HtmlFrames::insert`].
pub(crate) enum HtmlFrameEvent {
    /// The row's height changed.
    LayoutChanged,
    /// The reader asked for the live page.
    Open,
    /// The reader right-clicked the picture.
    Menu {
        position: Point<Pixels>,
        image: Arc<RenderImage>,
    },
}

type Rendered = Result<RenderedPage, RenderError>;
type Renderer = Rc<dyn Fn(RenderRequest, &mut Window, &mut App) -> Task<Rendered>>;

/// What a row is, from the doc.
pub(crate) struct PageRow {
    pub id: SharedString,
    pub page: PageRef,
    pub title: SharedString,
    /// The owner's name, when it's another device.
    pub device: Option<SharedString>,
}

/// One page in a transcript.
pub struct HtmlFrame {
    row: PageRow,
    loader: Loader,
    renderer: Renderer,
    /// Whether pages run here at all.
    supported: bool,
    /// The window and draw it was last painted in ([`window_drawn`]).
    painted_in: Option<(WindowId, u64)>,
    painted_at: Option<Instant>,
    /// The read under way. Dropping it gives this row's interest up.
    reading: Option<Task<()>>,
    /// The owner couldn't be read: when to try again. The tile stays through
    /// a retry, so the row doesn't jump to the placeholder and back.
    retry_at: Option<Instant>,
    picture: Option<Picture>,
    /// The render in the queue or running. Dropping it leaves the queue.
    rendering: Option<(PictureKey, Task<()>)>,
    /// A new width waiting to settle, and whether it has.
    settling: Option<(PictureKey, bool, Task<()>)>,
    failure: Option<Failure>,
}

impl EventEmitter<HtmlFrameEvent> for HtmlFrame {}

impl HtmlFrame {
    fn with_host(
        row: PageRow,
        loader: Loader,
        supported: bool,
        renderer: Renderer,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|this: &mut Self, cx| this.evict(cx)).detach();
        let this = cx.weak_entity();
        let store = cx.default_global::<PageStore>();
        store.frames.retain(|frame| frame.upgrade().is_some());
        store.frames.push(this);
        let failure = if is_page_path(&row.page.path) {
            store.failure(&row.page)
        } else {
            Some(Failure::Refused(PageRefused::NotAPage))
        };
        Self {
            row,
            loader,
            renderer,
            supported,
            painted_in: None,
            painted_at: None,
            reading: None,
            retry_at: None,
            picture: None,
            rendering: None,
            settling: None,
            failure,
        }
    }

    pub(crate) fn page(&self) -> &PageRef {
        &self.row.page
    }

    /// What the pane needs to show this row live.
    pub(crate) fn opening(&self) -> (PageRef, SharedString) {
        (self.row.page.clone(), self.row.title.clone())
    }

    pub(crate) fn shown(&self) -> Shown {
        if !self.supported {
            return Shown::Tile(Tile::Unsupported);
        }
        if let Some(picture) = &self.picture {
            if picture.empty {
                return Shown::Empty;
            }
            if let Some(image) = &picture.image {
                return Shown::Picture {
                    image: image.clone(),
                    aspect: picture.aspect,
                    cut: picture.cut,
                };
            }
        }
        match (self.failure, &self.picture, self.retry_at) {
            (Some(Failure::Refused(refused)), ..) => Shown::Tile(Tile::Refused(refused)),
            (Some(Failure::Unfinished), ..) => Shown::Tile(Tile::Unfinished),
            // An evicted picture keeps its height with its owner away too: a
            // tile would pull the list up by as much as 1,200 px.
            (None, Some(picture), _) => Shown::Held {
                aspect: picture.aspect,
                cut: picture.cut,
            },
            (None, None, Some(_)) => Shown::Tile(Tile::Unreachable),
            (None, None, None) => Shown::Placeholder,
        }
    }

    /// The row was painted at `width` CSS px. Every render starts here, so a
    /// row nobody sees costs nothing.
    pub(crate) fn painted(
        &mut self,
        width: f32,
        scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.painted_at = Some(cx.background_executor().now());
        let id = window.window_handle().window_id();
        let draw = cx.default_global::<PageStore>().draws.get(&id).copied();
        self.painted_in = Some((id, draw.unwrap_or_default()));
        if !self.supported || self.failure.is_some() || width < 1.0 {
            return;
        }
        // Another row, here or in another transcript, may have failed it.
        let failed = cx.default_global::<PageStore>().failure(&self.row.page);
        if failed.is_some() {
            self.failure = failed;
            // Nothing painted now reaches the frame being drawn.
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                this.update(cx, |_, cx| {
                    cx.emit(HtmlFrameEvent::LayoutChanged);
                    cx.notify();
                })
                .ok();
            });
            return;
        }
        let theme = page_theme(cx);
        let key = PictureKey::new(width, scale, theme.key);
        let current = self
            .picture
            .as_ref()
            .filter(|picture| picture.image.is_some() || picture.empty);
        if current.is_some_and(|picture| picture.key == key) {
            self.settling = None;
            self.rendering = None;
            return;
        }
        if self
            .rendering
            .as_ref()
            .is_some_and(|(wanted, _)| *wanted == key)
        {
            return;
        }
        // The picture scales at once: only a width that has stopped changing
        // is worth a process.
        if current.is_some_and(|picture| key.only_wider_or_narrower_than(&picture.key)) {
            match &self.settling {
                Some((waiting, true, _)) if *waiting == key => {}
                Some((waiting, false, _)) if *waiting == key => return,
                _ => {
                    self.settling = Some((key, false, self.settle(key, cx)));
                    return;
                }
            }
        }
        self.settling = None;
        self.start(key, theme, window, cx);
    }

    fn settle(&self, key: PictureKey, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_SETTLE).await;
            this.update(cx, |this, cx| {
                if let Some((waiting, settled, _)) = &mut this.settling
                    && *waiting == key
                {
                    *settled = true;
                    cx.notify();
                }
            })
            .ok();
        })
    }

    fn start(
        &mut self,
        key: PictureKey,
        theme: PageTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(html) = cx.default_global::<PageStore>().text(&self.row.page) else {
            self.read(cx);
            return;
        };
        let on_screen = self
            .picture
            .as_ref()
            .is_some_and(|picture| picture.image.is_some());
        let priority = if on_screen {
            PRIORITY_REFRESH
        } else {
            PRIORITY_NEW
        };
        let request = RenderRequest {
            html,
            width: key.width as f32,
            scale: key.scale as f32 / 100.0,
            theme,
            priority,
            still: cx
                .default_global::<PageStore>()
                .still
                .contains(&self.row.page),
        };
        let rendered = queue_render(
            self.row.page.clone(),
            request,
            self.renderer.clone(),
            window.window_handle(),
            cx,
        );
        let task = cx.spawn(async move |this, cx| {
            // Off screen, this row stops waiting. A render still queued leaves
            // with it, and one running finishes and is recorded regardless.
            let Some(Ok(outcome)) = while_on_screen(&this, rendered, cx).await else {
                this.update(cx, |this, _| this.rendering = None).ok();
                return;
            };
            let decoded = cx
                .background_spawn(async move { outcome.and_then(decode) })
                .await;
            this.update(cx, |this, cx| this.finish(key, decoded, cx))
                .ok();
        });
        self.rendering = Some((key, task));
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if self.reading.is_some() || self.retry_at.is_some_and(|at| now < at) {
            return;
        }
        let loader = Loader {
            engine: self.loader.engine.clone(),
            local_device: self.loader.local_device.clone(),
        };
        let text = page_text(self.row.page.clone(), loader, cx);
        self.reading = Some(cx.spawn(async move |this, cx| {
            let text = while_on_screen(&this, text, cx).await;
            this.update(cx, |this, cx| match text {
                Some(text) => this.read_done(text.map(|_| ()), cx),
                None => this.reading = None,
            })
            .ok();
        }));
    }

    fn read_done(&mut self, result: Result<(), ReadError>, cx: &mut Context<Self>) {
        self.reading = None;
        let now = cx.background_executor().now();
        self.retry_at = None;
        match result {
            Ok(()) => {}
            Err(ReadError::Unreachable) => self.retry_at = Some(now + READ_RETRY),
            Err(ReadError::Stalled) => self.retry_at = Some(now + READ_RETRY_STALLED),
            Err(ReadError::Refused(refused)) => self.fail(Failure::Refused(refused), cx),
        }
        // Text in hand renders on the next paint, or the tile shows.
        cx.emit(HtmlFrameEvent::LayoutChanged);
        cx.notify();
    }

    fn fail(&mut self, failure: Failure, cx: &mut Context<Self>) {
        self.failure = Some(failure);
        cx.default_global::<PageStore>()
            .fail(self.row.page.clone(), failure);
    }

    fn finish(
        &mut self,
        key: PictureKey,
        decoded: Result<Decoded, RenderError>,
        cx: &mut Context<Self>,
    ) {
        if self
            .rendering
            .as_ref()
            .is_some_and(|(wanted, _)| *wanted == key)
        {
            self.rendering = None;
        }
        match decoded {
            Ok(decoded) => {
                let aspect = decoded.aspect;
                let previous = self.picture.take();
                self.picture = Some(Picture {
                    key,
                    aspect,
                    cut: decoded.cut,
                    empty: decoded.image.is_none(),
                    image: decoded.image,
                });
                let moved = previous.as_ref().is_none_or(|old| {
                    (old.aspect - aspect).abs() > f32::EPSILON || old.empty != decoded.empty
                });
                if let Some(image) = previous.and_then(|old| old.image) {
                    release(image, cx);
                }
                if moved {
                    cx.emit(HtmlFrameEvent::LayoutChanged);
                }
                // After this update: the budget reads every row, this one too.
                self.retry_at = None;
                let keep = cx.entity_id();
                cx.defer(move |cx| enforce_budget(Some(keep), cx));
            }
            Err(RenderError::Unsupported) => {
                self.supported = false;
                cx.emit(HtmlFrameEvent::LayoutChanged);
            }
            Err(error) => {
                tracing::debug!(?error, page = %self.row.page.path, "page didn't render");
                self.fail(Failure::Unfinished, cx);
                cx.emit(HtmlFrameEvent::LayoutChanged);
            }
        }
        cx.notify();
    }

    /// Bytes this row's picture holds, CPU and GPU.
    fn retained(&self) -> usize {
        self.picture
            .as_ref()
            .and_then(|picture| picture.image.as_deref())
            .map_or(0, retained_bytes)
    }

    /// Its window has drawn without it since it was last painted.
    fn left_the_screen(&self, cx: &App) -> bool {
        self.painted_in.is_none_or(|(window, draw)| {
            cx.try_global::<PageStore>()
                .and_then(|store| store.draws.get(&window))
                .is_some_and(|latest| *latest > draw)
        })
    }

    /// Not painted by its window's last draw, and not for a while. Time alone
    /// would evict a row that's on screen and idle, and a window that isn't
    /// drawing has moved nothing off screen.
    fn off_screen(&self, now: Instant, cx: &App) -> bool {
        self.left_the_screen(cx)
            && self
                .painted_at
                .is_none_or(|at| now.saturating_duration_since(at) >= STALE_AFTER)
    }

    /// Give the pixels up. The shape stays, so the row keeps its height.
    fn evict(&mut self, cx: &mut App) {
        if let Some(image) = self
            .picture
            .as_mut()
            .and_then(|picture| picture.image.take())
        {
            release(image, cx);
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        cx.emit(HtmlFrameEvent::Open);
    }

    fn tile_text(&self, tile: Tile) -> (SharedString, SharedString, bool) {
        const UNAVAILABLE: &str = "Page unavailable";
        match tile {
            Tile::Unsupported => (UNAVAILABLE.into(), unsupported_note().into(), false),
            Tile::Refused(refused) => (UNAVAILABLE.into(), refused.note().into(), false),
            Tile::Unreachable => {
                let reason = match &self.row.device {
                    Some(device) => format!("{device} is offline"),
                    None if self.loader.local_device.as_deref()
                        == Some(self.row.page.owner.as_str()) =>
                    {
                        "Its file is missing.".to_string()
                    }
                    None => "The device that made it is offline".to_string(),
                };
                (UNAVAILABLE.into(), reason.into(), false)
            }
            Tile::Unfinished => (
                "This page didn’t finish rendering".into(),
                SharedString::default(),
                true,
            ),
        }
    }

    fn render_tile(&self, tile: Tile, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (heading, detail, open) = self.tile_text(tile);
        div()
            .debug_selector(|| "html-frame-tile".into())
            .w_full()
            .px(px(12.0))
            .py(px(12.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .text_color(theme.text)
                            .child(heading),
                    )
                    .when(!detail.is_empty(), |text| {
                        text.child(
                            div()
                                .text_size(crate::typography::ui_rems(12.0))
                                .text_color(theme.text_muted)
                                .child(detail),
                        )
                    }),
            )
            .when(open, |tile| {
                tile.child(
                    pill(theme)
                        .id("html-frame-open")
                        .flex_none()
                        .cursor_pointer()
                        .role(gpui::Role::Button)
                        .aria_label(format!("Open {}", self.row.title))
                        .on_click(cx.listener(|this, _, _, cx| this.open(cx)))
                        .child("Open"),
                )
            })
            .into_any_element()
    }

    /// The picture, or the room it needs: the same height either way.
    fn render_picture(
        &self,
        image: Option<Arc<RenderImage>>,
        aspect: f32,
        cut: bool,
        surface: Hsla,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let menu = image.clone();
        let label: SharedString = format!("Open {}", self.row.title).into();
        div()
            .id(SharedString::from(format!("html-frame-{}", self.row.id)))
            .debug_selector(|| "html-frame-picture".into())
            .group(CARD_GROUP)
            .relative()
            .w_full()
            .min_h(px(MIN_HEIGHT))
            .overflow_hidden()
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(label)
            .tab_index(0)
            .on_click(cx.listener(|this, _, _, cx| this.open(cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, event: &gpui::MouseDownEvent, _, cx| {
                    let Some(image) = menu.clone() else {
                        return;
                    };
                    cx.stop_propagation();
                    cx.emit(HtmlFrameEvent::Menu {
                        position: event.position,
                        image,
                    });
                }),
            )
            .child(
                div()
                    .debug_selector(|| "html-frame-image".into())
                    .w_full()
                    .aspect_ratio(aspect)
                    .when(image.is_none() && self.retry_at.is_some(), |frame| {
                        frame
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_muted)
                            .child("Page unavailable")
                    })
                    .when_some(image, |frame, image| {
                        frame.child(
                            img(image)
                                .size_full()
                                .object_fit(ObjectFit::Fill)
                                .rounded_bl(px(INNER_RADIUS))
                                .rounded_br(px(INNER_RADIUS)),
                        )
                    }),
            )
            .when(cut, |picture| {
                let clear = Hsla { a: 0.0, ..surface };
                picture.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(96.0))
                        .rounded_bl(px(INNER_RADIUS))
                        .rounded_br(px(INNER_RADIUS))
                        .flex()
                        .items_end()
                        .justify_center()
                        .pb(px(10.0))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(clear, 0.0),
                            linear_color_stop(surface, 1.0),
                        ))
                        .child(pill(theme).child("Open to see all")),
                )
            })
            .when(!cut, |picture| {
                picture.child(
                    div()
                        .absolute()
                        .top(px(8.0))
                        .right(px(8.0))
                        .opacity(0.0)
                        .group_hover(CARD_GROUP, |pill| pill.opacity(1.0))
                        .child(pill(theme).child("Open")),
                )
            })
            .into_any_element()
    }
}

fn pill(theme: &Theme) -> gpui::Div {
    div()
        .px(px(10.0))
        .py(px(3.0))
        .rounded(px(999.0))
        .border_1()
        .border_color(theme.border)
        .bg(Hsla {
            a: 1.0,
            ..crate::popover::surface_bg(theme)
        })
        .text_size(crate::typography::ui_rems(11.5))
        .text_color(theme.text)
}

impl Render for HtmlFrame {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let surface = Hsla { a: 1.0, ..theme.bg };
        let body = match self.shown() {
            Shown::Placeholder => div()
                .debug_selector(|| "html-frame-placeholder".into())
                .w_full()
                .h(px(PLACEHOLDER_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_faint)
                .child("Loading page…")
                .into_any_element(),
            Shown::Picture { image, aspect, cut } => {
                self.render_picture(Some(image), aspect, cut, surface, &theme, cx)
            }
            Shown::Held { aspect, cut } => {
                self.render_picture(None, aspect, cut, surface, &theme, cx)
            }
            Shown::Empty => div()
                .debug_selector(|| "html-frame-empty".into())
                .w_full()
                .h(px(MIN_HEIGHT))
                .flex()
                .items_center()
                .px(px(12.0))
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child("This page is empty")
                .into_any_element(),
            Shown::Tile(tile) => self.render_tile(tile, &theme, cx),
        };
        // Painted is what starts a render, so a row off screen never does.
        let frame = cx.weak_entity();
        let probe = canvas(
            move |bounds, window, cx| {
                let width = f32::from(bounds.size.width);
                let scale = window.scale_factor();
                frame
                    .update(cx, |frame, cx| frame.painted(width, scale, window, cx))
                    .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        // GPUI's header, so a page can't redraw it: it marks what's below as
        // coming from a page.
        div()
            .debug_selector(|| "html-frame".into())
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(surface)
            .overflow_hidden()
            .child(
                div()
                    .debug_selector(|| "html-frame-header".into())
                    .h(px(30.0))
                    .flex_none()
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .rounded_tl(px(INNER_RADIUS))
                    .rounded_tr(px(INNER_RADIUS))
                    .bg(theme.surface_card)
                    .child(
                        crate::icons::icon(crate::icons::GLOBE)
                            .size(px(13.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_muted)
                            .child(self.row.title.clone()),
                    ),
            )
            .child(div().relative().w_full().child(body).child(probe))
    }
}

/// A finished render, off the UI thread.
struct Decoded {
    /// `None` for an empty page, which has nothing to upload.
    image: Option<Arc<RenderImage>>,
    aspect: f32,
    cut: bool,
    empty: bool,
}

/// The renderer has already cut the picture to the page and to
/// `model::PAGE_MAX_HEIGHT`: this only turns it into BGRA for GPUI.
fn decode(rendered: RenderedPage) -> Result<Decoded, RenderError> {
    let cut = rendered.content_height > model::PAGE_MAX_HEIGHT;
    let aspect = rendered.width_px.max(1) as f32 / rendered.height_px.max(1) as f32;
    if rendered.content_height < 1.0 {
        return Ok(Decoded {
            image: None,
            aspect,
            cut,
            empty: true,
        });
    }
    let image = decode_png(rendered.png).map_err(RenderError::Failed)?;
    Ok(Decoded {
        image: Some(image),
        aspect,
        cut,
        empty: false,
    })
}

fn decode_png(png: Vec<u8>) -> Result<Arc<RenderImage>, String> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(SnapshotLimits::FULL_PAGE.max_width as u32);
    limits.max_image_height = Some(SnapshotLimits::FULL_PAGE.max_height as u32);
    limits.max_alloc = Some(128 * 1024 * 1024);
    let mut reader = image::ImageReader::with_format(Cursor::new(png), image::ImageFormat::Png);
    reader.limits(limits);
    let mut pixels = reader
        .decode()
        .map_err(|error| error.to_string())?
        .into_rgba8();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

/// Copy image: a page has no image file, so its picture goes back to a PNG,
/// off the UI thread.
pub(crate) fn copy_picture(picture: Arc<RenderImage>, cx: &mut App) -> Task<()> {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let png = cx
            .background_spawn(async move { picture_png(&picture) })
            .await;
        if let Some(png) = png {
            let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, png);
            cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image)));
        }
    })
}

/// A transcript's column in CSS px: the setting, inside the rows' gutters.
pub(crate) fn column_width(content: f32, list: f32, right_reserve: f32) -> f32 {
    if list > 0.0 {
        content.min((list - 96.0 - right_reserve).max(1.0))
    } else {
        content
    }
}

/// A picture as a PNG again.
fn picture_png(image: &RenderImage) -> Option<Vec<u8>> {
    let size = image.size(0);
    let mut pixels = image.as_bytes(0)?.to_vec();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let pixels = image::RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, pixels)?;
    let mut out = Cursor::new(Vec::new());
    pixels.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Pixels leave every window's sprite atlas once the current update ends.
fn release(image: Arc<RenderImage>, cx: &mut App) {
    cx.defer(move |cx| cx.drop_image(image, None));
}

/// Over budget: drop the least recently painted pictures, in any transcript.
/// The painted set may exceed the budget; it's never evicted, and `keep` is the
/// picture that just landed.
///
/// A row is too young to drop for [`STALE_AFTER`] after it leaves the screen,
/// so a pass that ends over budget with such a row comes back once it isn't.
/// Those rows are gone by then, so that can't repeat by itself. With only
/// painted rows left there's nothing to wait for, and no timer: a draw moves
/// things, and [`window_drawn`] asks again.
fn enforce_budget(keep: Option<EntityId>, cx: &mut App) {
    let now = cx.background_executor().now();
    let frames: Vec<Entity<HtmlFrame>> = cx
        .default_global::<PageStore>()
        .frames
        .iter()
        .filter_map(WeakEntity::upgrade)
        .collect();
    let mut total: usize = frames.iter().map(|frame| frame.read(cx).retained()).sum();
    while total > BUDGET_BYTES {
        let oldest = frames
            .iter()
            .filter(|frame| {
                let row = frame.read(cx);
                Some(frame.entity_id()) != keep && row.retained() > 0 && row.off_screen(now, cx)
            })
            .min_by_key(|frame| frame.read(cx).painted_at)
            .cloned();
        let Some(frame) = oldest else { break };
        total -= frame.read(cx).retained();
        frame.update(cx, |frame, cx| frame.evict(cx));
    }
    let over = total > BUDGET_BYTES;
    let leaving = frames.iter().any(|frame| {
        let row = frame.read(cx);
        row.retained() > 0 && row.left_the_screen(cx)
    });
    cx.default_global::<PageStore>().over_budget = over;
    if over && leaving {
        schedule_budget_pass(cx);
    }
}

/// One pass, one [`STALE_AFTER`] from now.
fn schedule_budget_pass(cx: &mut App) {
    if cx.default_global::<PageStore>().budget_pass.is_some() {
        return;
    }
    let pass = cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(STALE_AFTER).await;
        cx.update(|cx| {
            cx.default_global::<PageStore>().budget_pass = None;
            enforce_budget(None, cx);
        });
    });
    cx.default_global::<PageStore>().budget_pass = Some(pass);
}

/// A transcript's page rows.
#[derive(Default)]
pub(crate) struct HtmlFrames {
    frames: HashMap<SharedString, Entity<HtmlFrame>>,
}

impl HtmlFrames {
    /// The row's frame, and whether it's new. A row whose part now names
    /// another file gets a new one.
    pub(crate) fn row(
        &mut self,
        id: &SharedString,
        owner: &str,
        path: &str,
        title: &str,
        state: &Entity<crate::state::AppState>,
        cx: &mut App,
    ) -> (Entity<HtmlFrame>, bool) {
        let page = PageRef {
            owner: owner.to_owned(),
            path: path.to_owned(),
        };
        if let Some(frame) = self.frames.get(id)
            && *frame.read(cx).page() == page
        {
            return (frame.clone(), false);
        }
        let state = state.read(cx);
        let local = state.local_device_id.as_deref() == Some(owner);
        let device = state.devices.iter().find(|device| device.id == owner);
        let row = PageRow {
            id: id.clone(),
            page,
            title: title.to_owned().into(),
            device: device
                .filter(|_| !local)
                .map(|device| device.name.clone().into()),
        };
        let loader = Loader {
            engine: state.engine().cloned(),
            local_device: state.local_device_id.clone(),
        };
        (self.insert(row, loader, cx), true)
    }

    pub(crate) fn insert(
        &mut self,
        row: PageRow,
        loader: Loader,
        cx: &mut App,
    ) -> Entity<HtmlFrame> {
        let id = row.id.clone();
        let frame = cx.new(|cx| {
            HtmlFrame::with_host(
                row,
                loader,
                pages_available(),
                Rc::new(PageRenderer::render),
                cx,
            )
        });
        self.frames.insert(id, frame.clone());
        frame
    }

    /// Rows that left the transcript (a chat switch, compact folds) go with
    /// their pictures and any render they had waiting.
    pub(crate) fn retain_rows(&mut self, live: impl Fn(&str) -> bool) {
        self.frames.retain(|row, _| live(row));
    }

    pub(crate) fn clear(&mut self) {
        self.frames.clear();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
}

#[cfg(feature = "ui-fixture")]
impl HtmlFrames {
    pub(crate) fn fixture_shown(&self, row: &SharedString, cx: &App) -> String {
        let Some(frame) = self.frames.get(row) else {
            return "unpainted".into();
        };
        let frame = frame.read(cx);
        match frame.shown() {
            Shown::Placeholder => "placeholder".into(),
            Shown::Picture { cut, .. } => if cut { "picture, cut" } else { "picture" }.into(),
            Shown::Held { .. } => "held".into(),
            Shown::Empty => "empty".into(),
            Shown::Tile(tile) => {
                let (heading, detail, _) = frame.tile_text(tile);
                format!("tile: {heading} / {detail}")
            }
        }
    }

    pub(crate) fn fixture_stats(&self, cx: &App) -> (usize, usize) {
        let retained = self.frames.values().map(|frame| frame.read(cx).retained());
        retained.fold((0, 0), |(count, bytes), held| {
            (count + usize::from(held > 0), bytes + held)
        })
    }

    /// The theme each row's picture was made for.
    pub(crate) fn fixture_themes(&self, cx: &App) -> Vec<u64> {
        self.frames
            .values()
            .filter_map(|frame| Some(frame.read(cx).picture.as_ref()?.key.theme))
            .collect()
    }

    pub(crate) fn fixture_picture(&self, row: &SharedString, cx: &App) -> Option<Arc<RenderImage>> {
        self.frames
            .get(row)?
            .read(cx)
            .picture
            .as_ref()?
            .image
            .clone()
    }

    pub(crate) fn fixture_open(&self, row: &SharedString, cx: &mut App) {
        if let Some(frame) = self.frames.get(row) {
            frame.update(cx, |frame, cx| frame.open(cx));
        }
    }
}

#[cfg(feature = "ui-fixture")]
impl crate::transcript::Transcript {
    /// What each page row shows, in transcript order.
    pub fn fixture_pages(&self, cx: &App) -> Vec<(SharedString, String)> {
        self.page_rows()
            .map(|row| (row.clone(), self.html_frames.fixture_shown(row, cx)))
            .collect()
    }

    /// `(pictures resident, retained bytes)`.
    pub fn fixture_page_stats(&self, cx: &App) -> (usize, usize) {
        self.html_frames.fixture_stats(cx)
    }

    /// What each picture was made for: it changes with the theme.
    pub fn fixture_page_themes(&self, cx: &App) -> Vec<u64> {
        self.html_frames.fixture_themes(cx)
    }

    /// Right-click a page's picture and pick Copy image.
    pub fn fixture_copy_page(
        &mut self,
        row: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(picture) = self.html_frames.fixture_picture(row, cx) {
            let at = gpui::point(px(420.), px(260.));
            self.open_image_menu(String::new(), Vec::new(), at, Some(picture), window, cx);
            self.dispatch_image_menu(0, cx);
        }
    }

    /// Click a page's picture.
    pub fn fixture_open_page(&mut self, row: &SharedString, cx: &mut Context<Self>) {
        self.html_frames.fixture_open(row, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::EngineHandle;
    use base64::Engine as _;
    use gpui::{TestAppContext, VisualTestContext};
    use std::cell::{Cell, RefCell};

    thread_local! {
        /// What [`pages_available`] says here.
        pub(super) static PAGES: Cell<bool> = const { Cell::new(false) };
    }

    const PATH: &str = "/u/h_4317daaa-37fe-471c-9ea2-d54dadbaf4a9-page.html";
    /// Stored pages, as many as a test needs.
    fn page_path(n: u32) -> String {
        format!("/u/h_{n:08x}-37fe-471c-9ea2-d54dadbaf4a9-page.html")
    }
    const WIDE: f32 = 800.0;
    /// The row at [`WIDE`], inside the card's border.
    const INNER: f32 = WIDE - 2.0;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([10, 20, 30, 255]));
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn rendered(width: u32, height: u32, content_height: f32) -> RenderedPage {
        RenderedPage {
            png: png(width, height),
            width_px: width,
            height_px: height,
            content_height,
            console: Vec::new(),
            still: false,
        }
    }

    /// Stands in for `PageRenderer`: records what it's asked, and answers
    /// with whatever `next` holds.
    #[derive(Default)]
    struct Stub {
        asked: RefCell<Vec<(f32, u8)>>,
        /// Whether each render was told the page is still.
        told_still: RefCell<Vec<bool>>,
        next: RefCell<Option<Box<dyn Fn() -> Rendered>>>,
        /// While set, renders wait: one that's still going.
        gate: RefCell<Option<futures::future::Shared<futures::channel::oneshot::Receiver<()>>>>,
    }

    impl Stub {
        fn answering(answer: impl Fn() -> Rendered + 'static) -> Rc<Self> {
            let stub = Rc::new(Self::default());
            *stub.next.borrow_mut() = Some(Box::new(answer));
            stub
        }

        fn calls(&self) -> usize {
            self.asked.borrow().len()
        }

        /// Renders wait until the sender goes.
        fn hold(&self) -> futures::channel::oneshot::Sender<()> {
            use futures::FutureExt as _;
            let (sender, answer) = futures::channel::oneshot::channel();
            *self.gate.borrow_mut() = Some(answer.shared());
            sender
        }

        fn renderer(self: &Rc<Self>) -> Renderer {
            let stub = self.clone();
            Rc::new(move |request, _, cx| {
                stub.asked
                    .borrow_mut()
                    .push((request.width, request.priority));
                stub.told_still.borrow_mut().push(request.still);
                let answer = stub.next.borrow().as_ref().expect("an answer")();
                match stub.gate.borrow().clone() {
                    Some(gate) => cx.background_spawn(async move {
                        gate.await.ok();
                        answer
                    }),
                    None => Task::ready(answer),
                }
            })
        }
    }

    fn row(path: &str) -> PageRow {
        PageRow {
            id: "row-1".into(),
            page: PageRef {
                owner: "dev-a".into(),
                path: path.into(),
            },
            title: "Latency".into(),
            device: None,
        }
    }

    fn loader(engine: Option<EngineHandle>) -> Loader {
        Loader {
            engine,
            local_device: Some("dev-a".into()),
        }
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::dark());
        });
    }

    /// A window holding a frame at a width the test picks: a row in a list.
    struct Host {
        frame: Entity<HtmlFrame>,
        width: Rc<Cell<f32>>,
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            // What the shell does for a real window.
            window_drawn(window, cx);
            div().w(px(self.width.get())).child(self.frame.clone())
        }
    }

    thread_local! {
        static HOST_WIDTH: Rc<Cell<f32>> = Rc::new(Cell::new(WIDE));
    }

    fn hosted<'a>(
        cx: &'a mut TestAppContext,
        build: impl FnOnce(&mut Context<HtmlFrame>) -> HtmlFrame + 'static,
    ) -> (Entity<HtmlFrame>, &'a mut VisualTestContext) {
        let width = HOST_WIDTH.with(Rc::clone);
        width.set(WIDE);
        let (host, cx) = cx.add_window_view(move |_, cx| Host {
            frame: cx.new(build),
            width,
        });
        let frame = host.read_with(cx, |host, _| host.frame.clone());
        (frame, cx)
    }

    /// A frame with its text already cached, in a window.
    fn frame<'a>(
        cx: &'a mut TestAppContext,
        stub: &Rc<Stub>,
        supported: bool,
    ) -> (Entity<HtmlFrame>, &'a mut VisualTestContext) {
        init(cx);
        let renderer = stub.renderer();
        cx.update(|cx| {
            cx.default_global::<PageStore>().remember(
                PageRef {
                    owner: "dev-a".into(),
                    path: PATH.into(),
                },
                "<p>hello</p>".into(),
            );
        });
        hosted(cx, move |cx| {
            HtmlFrame::with_host(row(PATH), loader(None), supported, renderer, cx)
        })
    }

    fn shown(frame: &Entity<HtmlFrame>, cx: &mut VisualTestContext) -> Shown {
        cx.run_until_parked();
        frame.read_with(cx, |frame, _| frame.shown())
    }

    fn has_picture(frame: &Entity<HtmlFrame>, cx: &mut VisualTestContext) -> bool {
        matches!(shown(frame, cx), Shown::Picture { .. })
    }

    /// Draw the window with the row `width` wide.
    fn paint(_frame: &Entity<HtmlFrame>, width: f32, cx: &mut VisualTestContext) {
        HOST_WIDTH.with(|host| host.set(width));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }

    #[test]
    fn only_a_stored_pages_name_is_a_page() {
        let id = "h_4317daaa-37fe-471c-9ea2-d54dadbaf4a9";
        for path in [
            format!("/u/{id}-page.html"),
            format!("{id}-page.html"),
            format!(r"C:\Users\me\uploads\{id}-page.html"),
        ] {
            assert!(is_page_path(&path), "{path}");
        }
        for path in [
            String::new(),
            "-page.html".into(),
            "/u/-page.html".into(),
            "/u/page.html".into(),
            "/u/x.html".into(),
            "/u/secret.txt".into(),
            format!("/u/{id}-page.html/../id_rsa"),
            format!("/u/{id}-page.html.png"),
            format!("/u/{id}-PAGE.HTML"),
            format!(r"\\attacker\share\{id}-page.html"),
            format!("//attacker/share/{id}-page.html"),
            format!(r"\\?\C:\u\{id}-page.html"),
            format!("C:{id}-page.html"),
            // Any upload.
            "/u/deadbeef-report-page.html".into(),
            // An upload whose id a peer chose: `{id8}-{name}`.
            "/u/h_abcdef-report-page.html".into(),
            "/u/h_abcdef-37fe-471c-9ea2-d54dadbaf4a9-page.html".into(),
            "/u/h_abcdef-a-37fe-471c-9ea2-d54dadbaf4a9-page.html".into(),
            // Only the shape of an id.
            "/u/h_4317DAAA-37fe-471c-9ea2-d54dadbaf4a9-page.html".into(),
            "/u/h_4317daaa-37fe-471c-9ea2-d54dadbaf4a9-x-page.html".into(),
        ] {
            assert!(!is_page_path(&path), "{path}");
        }
    }

    #[test]
    fn a_page_is_utf8_and_within_the_limit() {
        assert_eq!(accept_page(b"<p>".to_vec()).unwrap().as_ref(), "<p>");
        let most = vec![b'x'; HTML_PAGE_MAX_BYTES];
        assert_eq!(accept_page(most).unwrap().len(), HTML_PAGE_MAX_BYTES);
        let over = vec![b'x'; HTML_PAGE_MAX_BYTES + 1];
        assert_eq!(accept_page(over), Err(PageRefused::TooLarge));
        assert_eq!(accept_page(vec![0xff, 0xfe]), Err(PageRefused::NotText));
    }

    #[test]
    fn the_text_cache_stays_within_its_budget_and_keeps_the_newest() {
        let page = |n: u32| PageRef {
            owner: "d".into(),
            path: format!("/u/{n}-page.html"),
        };
        let text = || -> Arc<str> { "x".repeat(6 * 1024 * 1024).into() };
        let mut store = PageStore::default();
        store.remember(page(1), text());
        store.remember(page(2), text());
        assert!(store.text(&page(1)).is_some(), "touching keeps it");
        store.remember(page(3), text());
        assert!(store.text(&page(2)).is_none(), "the least recent goes");
        assert!(store.text(&page(1)).is_some());
        assert!(store.text_bytes <= TEXT_BUDGET_BYTES);
        store.remember(page(3), text());
        assert_eq!(store.texts.len(), 2, "a page replaces itself");
        let huge: Arc<str> = "x".repeat(TEXT_BUDGET_BYTES + 1).into();
        store.remember(page(4), huge);
        assert!(store.text(&page(4)).is_some());
        assert_eq!(store.texts.len(), 1);
    }

    #[test]
    fn a_picture_decodes_to_bgra_and_copies_back_to_a_png() {
        let image = decode_png(png(4, 2)).unwrap();
        assert_eq!(&image.as_bytes(0).unwrap()[..4], &[30, 20, 10, 255]);
        let copied = picture_png(&image).unwrap();
        assert_eq!(model::png_dimensions(&copied), Some((4, 2)));
        assert!(decode_png(b"nope".to_vec()).is_err());
        // Past what the renderer can make: refused before it's allocated.
        let wide = png(SnapshotLimits::FULL_PAGE.max_width as u32 + 1, 1);
        assert!(decode_png(wide).is_err());
    }

    #[gpui::test]
    fn a_painted_row_goes_from_placeholder_to_picture(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Ok(rendered(1600, 1200, 600.0)));
        let gate = stub.hold();
        let (frame, cx) = frame(cx, &stub, true);
        assert!(matches!(shown(&frame, cx), Shown::Placeholder));
        assert_eq!(stub.asked.borrow()[0], (INNER, PRIORITY_NEW));
        drop(gate);
        cx.run_until_parked();
        let Shown::Picture { aspect, cut, .. } = shown(&frame, cx) else {
            panic!("no picture");
        };
        assert!(!cut);
        assert_eq!(aspect, 1600.0 / 1200.0);
        // Once per key: painting again asks for nothing.
        paint(&frame, WIDE, cx);
        assert_eq!(stub.calls(), 1);
    }

    #[gpui::test]
    fn the_row_takes_the_pictures_height_at_its_width(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Ok(rendered(1600, 1200, 600.0)));
        let gate = stub.hold();
        let (frame, cx) = frame(cx, &stub, true);
        cx.run_until_parked();
        let before = cx.debug_bounds("html-frame-placeholder").unwrap();
        assert_eq!(f32::from(before.size.height), PLACEHOLDER_HEIGHT);
        let width = f32::from(before.size.width);
        assert_eq!(width, INNER);
        drop(gate);
        cx.run_until_parked();
        assert!(has_picture(&frame, cx));
        let image = cx.debug_bounds("html-frame-image").unwrap();
        assert_eq!(f32::from(image.size.width), width);
        assert_eq!(f32::from(image.size.height), width * 0.75);
        // It scales with the row straight away, ahead of any new render.
        paint(&frame, 402.0, cx);
        let image = cx.debug_bounds("html-frame-image").unwrap();
        assert_eq!(f32::from(image.size.width), 400.0);
        assert_eq!(f32::from(image.size.height), 300.0);
    }

    #[gpui::test]
    fn a_short_page_gets_the_shortest_card(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Ok(rendered(800, 10, 10.0)));
        let (frame, cx) = frame(cx, &stub, true);
        assert!(has_picture(&frame, cx));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let picture = cx.debug_bounds("html-frame-picture").unwrap();
        assert_eq!(f32::from(picture.size.height), MIN_HEIGHT);
    }

    #[gpui::test]
    fn a_tall_page_is_cut_and_says_so(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Ok(rendered(800, 1200, 3000.0)));
        let (frame, cx) = frame(cx, &stub, true);
        paint(&frame, WIDE, cx);
        let Shown::Picture { cut, .. } = shown(&frame, cx) else {
            panic!("no picture");
        };
        assert!(cut);
        // Exactly at the limit nothing is hidden.
        let stub = Stub::answering(|| Ok(rendered(800, 1200, model::PAGE_MAX_HEIGHT)));
        assert!(
            !decode(stub.next.borrow().as_ref().unwrap()().unwrap())
                .unwrap()
                .cut
        );
    }

    #[gpui::test]
    fn an_empty_page_says_so_and_holds_no_pixels(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Ok(rendered(800, 1, 0.0)));
        let (frame, cx) = frame(cx, &stub, true);
        paint(&frame, WIDE, cx);
        assert!(matches!(shown(&frame, cx), Shown::Empty));
        assert_eq!(frame.read_with(cx, |frame, _| frame.retained()), 0);
        paint(&frame, WIDE, cx);
        assert_eq!(stub.calls(), 1, "an empty page isn't rendered again");
    }

    #[gpui::test]
    fn a_platform_with_no_pages_shows_the_tile_and_runs_nothing(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| panic!("nothing renders here"));
        let (frame, cx) = frame(cx, &stub, false);
        cx.run_until_parked();
        assert!(matches!(shown(&frame, cx), Shown::Tile(Tile::Unsupported)));
        paint(&frame, WIDE, cx);
        assert_eq!(stub.calls(), 0);
        assert!(cx.debug_bounds("html-frame-tile").is_some());
        let (heading, detail, open) =
            frame.read_with(cx, |frame, _| frame.tile_text(Tile::Unsupported));
        assert_eq!(heading, "Page unavailable");
        assert_eq!(detail, unsupported_note());
        assert!(!open, "there's nothing to open it with");
    }

    /// The real gate: anywhere that hasn't passed the leak test is a tile.
    #[test]
    fn only_macos_can_have_pages_in_a_shipped_build() {
        if !cfg!(target_os = "macos") {
            assert!(!ViewPolicy::pages_supported());
        }
    }

    /// A row built the way the transcript builds one asks the real gate.
    #[gpui::test]
    fn a_new_row_starts_from_the_gate(cx: &mut TestAppContext) {
        init(cx);
        let cx = cx.add_empty_window();
        for (available, tile) in [(false, true), (true, false)] {
            set_pages_for_test(available);
            let frame =
                cx.update(|_, cx| HtmlFrames::default().insert(row(PATH), loader(None), cx));
            let shown = frame.read_with(cx, |frame, _| frame.shown());
            assert_eq!(matches!(shown, Shown::Tile(Tile::Unsupported)), tile);
        }
        set_pages_for_test(false);
    }

    #[gpui::test]
    fn the_renderer_saying_unsupported_is_the_tile_too(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Err(RenderError::Unsupported));
        let (frame, cx) = frame(cx, &stub, true);
        paint(&frame, WIDE, cx);
        assert!(matches!(shown(&frame, cx), Shown::Tile(Tile::Unsupported)));
        paint(&frame, WIDE + 10.0, cx);
        assert_eq!(stub.calls(), 1);
    }

    #[gpui::test]
    fn a_failed_page_shows_a_tile_with_open_and_is_not_tried_again(cx: &mut TestAppContext) {
        for error in [
            RenderError::TimedOut,
            RenderError::Crashed,
            RenderError::Failed("x".into()),
        ] {
            let stub = {
                let error = error.clone();
                Stub::answering(move || Err(error.clone()))
            };
            let mut test = cx.clone();
            test.update(|cx| {
                cx.default_global::<PageStore>().failed.clear();
            });
            let (frame, cx) = self::frame(&mut test, &stub, true);
            paint(&frame, WIDE, cx);
            assert!(
                matches!(shown(&frame, cx), Shown::Tile(Tile::Unfinished)),
                "{error:?}"
            );
            let (heading, _, open) =
                frame.read_with(cx, |frame, _| frame.tile_text(Tile::Unfinished));
            assert_eq!(heading, "This page didn’t finish rendering");
            assert!(open);
            // A new width, or a new row for the same page after a chat
            // switch, doesn't run it again.
            paint(&frame, WIDE + 100.0, cx);
            let renderer = stub.renderer();
            let again =
                cx.new(|cx| HtmlFrame::with_host(row(PATH), loader(None), true, renderer, cx));
            assert!(matches!(shown(&again, cx), Shown::Tile(Tile::Unfinished)));
            assert_eq!(stub.calls(), 1, "{error:?}");
        }
    }

    #[gpui::test]
    fn a_failed_new_render_keeps_the_picture_it_has(cx: &mut TestAppContext) {
        let good = Rc::new(Cell::new(true));
        let answer = good.clone();
        let stub = Stub::answering(move || {
            if answer.get() {
                Ok(rendered(800, 400, 200.0))
            } else {
                Err(RenderError::TimedOut)
            }
        });
        let (frame, cx) = frame(cx, &stub, true);
        paint(&frame, WIDE, cx);
        assert!(has_picture(&frame, cx));
        good.set(false);
        crate::theme::bump_style_generation();
        cx.update(|_, cx| cx.set_global(Theme::light()));
        paint(&frame, WIDE, cx);
        assert_eq!(stub.calls(), 2);
        assert!(has_picture(&frame, cx));
        crate::theme::bump_style_generation();
        cx.update(|_, cx| cx.set_global(Theme::dark()));
        paint(&frame, WIDE, cx);
        assert_eq!(stub.calls(), 2, "a failed page isn't retried");
    }

    #[gpui::test]
    fn a_theme_change_renders_at_once_and_keeps_the_old_picture_meanwhile(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Ok(rendered(800, 400, 200.0)));
        let (frame, cx) = frame(cx, &stub, true);
        paint(&frame, WIDE, cx);
        let old = match shown(&frame, cx) {
            Shown::Picture { image, .. } => image,
            _ => panic!("no picture"),
        };
        crate::theme::bump_style_generation();
        cx.update(|_, cx| cx.set_global(Theme::light()));
        let gate = stub.hold();
        paint(&frame, WIDE, cx);
        assert_eq!(stub.calls(), 2);
        match shown(&frame, cx) {
            Shown::Picture { image, .. } => assert!(Arc::ptr_eq(&image, &old)),
            _ => panic!("the old picture stays until the new one lands"),
        }
        drop(gate);
        cx.run_until_parked();
        match shown(&frame, cx) {
            Shown::Picture { image, .. } => assert!(!Arc::ptr_eq(&image, &old)),
            _ => panic!("no picture"),
        }
    }

    #[gpui::test]
    fn a_new_width_renders_once_it_stops_changing(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Ok(rendered(800, 400, 200.0)));
        let (frame, cx) = frame(cx, &stub, true);
        paint(&frame, WIDE, cx);
        assert_eq!(stub.calls(), 1);
        for width in [700.0, 650.0, 600.0] {
            paint(&frame, width, cx);
            cx.executor().advance_clock(RESIZE_SETTLE / 2);
            cx.run_until_parked();
        }
        assert_eq!(stub.calls(), 1, "still moving");
        assert!(has_picture(&frame, cx), "the old picture scales meanwhile");
        cx.executor().advance_clock(RESIZE_SETTLE);
        cx.run_until_parked();
        paint(&frame, 600.0, cx);
        assert_eq!(stub.calls(), 2);
        assert_eq!(stub.asked.borrow()[1], (598.0, PRIORITY_REFRESH));
    }

    /// The widths after the first, with the page reporting `still`.
    fn told_still_on_a_new_width(still: bool, cx: &mut TestAppContext) -> Vec<bool> {
        let stub = Stub::answering(move || {
            Ok(RenderedPage {
                still,
                ..rendered(800, 400, 200.0)
            })
        });
        let (frame, cx) = frame(cx, &stub, true);
        paint(&frame, WIDE, cx);
        paint(&frame, 600.0, cx);
        cx.executor().advance_clock(RESIZE_SETTLE);
        cx.run_until_parked();
        paint(&frame, 600.0, cx);
        assert_eq!(stub.calls(), 2);
        stub.told_still.take()
    }

    #[gpui::test]
    fn a_page_found_still_skips_the_wait_from_then_on(cx: &mut TestAppContext) {
        assert_eq!(told_still_on_a_new_width(true, cx), [false, true]);
    }

    #[gpui::test]
    fn a_page_that_kept_drawing_keeps_its_wait(cx: &mut TestAppContext) {
        assert_eq!(told_still_on_a_new_width(false, cx), [false, false]);
    }

    #[gpui::test]
    fn an_evicted_picture_keeps_its_height_and_comes_back(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Ok(rendered(1600, 800, 400.0)));
        let (frame, cx) = frame(cx, &stub, true);
        assert!(has_picture(&frame, cx));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let before = cx.debug_bounds("html-frame-image").unwrap();
        let calls = stub.calls();
        frame.update(cx, |frame, cx| {
            frame.evict(cx);
            cx.notify();
        });
        assert!(matches!(
            frame.read_with(cx, |frame, _| frame.shown()),
            Shown::Held { .. }
        ));
        assert_eq!(frame.read_with(cx, |frame, _| frame.retained()), 0);
        // Drawing the row again is what brings it back, at the same height.
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let after = cx.debug_bounds("html-frame-image").unwrap();
        assert_eq!(after.size, before.size);
        assert_eq!(stub.calls(), calls + 1, "it renders again from cached text");
        assert_eq!(
            stub.asked.borrow().last().map(|(_, priority)| *priority),
            Some(PRIORITY_NEW),
            "with nothing on screen, it goes ahead of a row that has a picture"
        );
        assert!(has_picture(&frame, cx));
    }

    #[gpui::test]
    fn a_render_waiting_for_a_row_that_scrolled_away_leaves_the_queue(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Ok(rendered(800, 400, 200.0)));
        let _gate = stub.hold();
        let (frame, cx) = frame(cx, &stub, true);
        cx.run_until_parked();
        assert!(frame.read_with(cx, |frame, _| frame.rendering.is_some()));
        // The transcript draws on without this row.
        cx.update(|window, cx| window_drawn(window, cx));
        cx.executor().advance_clock(STALE_AFTER * 2);
        cx.run_until_parked();
        assert!(frame.read_with(cx, |frame, _| frame.rendering.is_none()));
    }

    /// The row was in its window's latest draw.
    fn mark_painted(frame: &Entity<HtmlFrame>, cx: &mut VisualTestContext) {
        let frame = frame.clone();
        cx.update(|window, cx| {
            let id = window.window_handle().window_id();
            let draw = cx.default_global::<PageStore>().draws.get(&id).copied();
            frame.update(cx, |frame, _| {
                frame.painted_in = Some((id, draw.unwrap_or_default()));
            });
        });
    }

    fn insert_painted(
        frames: &mut HtmlFrames,
        id: &str,
        cx: &mut VisualTestContext,
    ) -> Entity<HtmlFrame> {
        let frame = cx.update(|_, cx| {
            frames.insert(
                PageRow {
                    id: id.to_string().into(),
                    ..row(PATH)
                },
                loader(None),
                cx,
            )
        });
        frame.update(cx, |frame, cx| {
            // 2048² BGRA: 16 MiB of CPU and 16 of GPU.
            let image = Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::new(2048, 2048),
            )]));
            frame.picture = Some(Picture {
                key: PictureKey::new(WIDE, 2.0, 1),
                aspect: 1.0,
                cut: false,
                empty: false,
                image: Some(image),
            });
            frame.painted_at = Some(cx.background_executor().now());
        });
        mark_painted(&frame, cx);
        frame
    }

    #[gpui::test]
    fn the_budget_spares_painted_rows_and_drops_the_oldest(cx: &mut TestAppContext) {
        init(cx);
        let cx = cx.add_empty_window();
        let mut frames = HtmlFrames::default();
        let a = insert_painted(&mut frames, "a", cx);
        let b = insert_painted(&mut frames, "b", cx);
        let c = insert_painted(&mut frames, "c", cx);
        // All three painted just now: over budget, and nothing goes.
        let keep = c.entity_id();
        cx.update(|_, cx| enforce_budget(Some(keep), cx));
        for frame in [&a, &b, &c] {
            assert!(frame.read_with(cx, |frame, _| frame.retained()) > 0);
        }
        // Time passes with `a` off screen and `b` still painted in the
        // window's last draw, however long ago that was.
        cx.executor().advance_clock(STALE_AFTER * 2);
        cx.update(|window, cx| window_drawn(window, cx));
        mark_painted(&b, cx);
        mark_painted(&c, cx);
        cx.update(|_, cx| enforce_budget(Some(keep), cx));
        assert_eq!(a.read_with(cx, |frame, _| frame.retained()), 0);
        assert!(b.read_with(cx, |frame, _| frame.retained()) > 0);
        // The row that just got a picture is spared whatever its age.
        cx.update(|window, cx| window_drawn(window, cx));
        cx.executor().advance_clock(STALE_AFTER * 2);
        let d = insert_painted(&mut frames, "d", cx);
        cx.update(|_, cx| enforce_budget(Some(d.entity_id()), cx));
        assert_eq!(c.read_with(cx, |frame, _| frame.retained()), 0);
        assert_eq!(b.read_with(cx, |frame, _| frame.retained()), 0);
        assert!(d.read_with(cx, |frame, _| frame.retained()) > 0);
    }

    #[gpui::test]
    fn a_chat_switch_lets_go_of_every_row(cx: &mut TestAppContext) {
        init(cx);
        let cx = cx.add_empty_window();
        let mut frames = HtmlFrames::default();
        let kept = insert_painted(&mut frames, "kept", cx).downgrade();
        let gone = insert_painted(&mut frames, "gone", cx).downgrade();
        frames.retain_rows(|row| row == "kept");
        cx.run_until_parked();
        assert!(gone.upgrade().is_none());
        assert!(kept.upgrade().is_some());
        frames.clear();
        cx.run_until_parked();
        assert!(kept.upgrade().is_none());
        assert!(frames.is_empty());
    }

    #[gpui::test]
    fn an_evicted_picture_keeps_its_height_with_the_owner_away(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Ok(rendered(1600, 800, 400.0)));
        let (frame, cx) = frame(cx, &stub, true);
        assert!(has_picture(&frame, cx));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let before = cx.debug_bounds("html-frame-image").unwrap();
        cx.update(|_, cx| cx.default_global::<PageStore>().texts.clear());
        frame.update(cx, |frame, cx| {
            frame.evict(cx);
            frame.retry_at = Some(cx.background_executor().now() + READ_RETRY);
            cx.notify();
        });
        assert!(matches!(shown(&frame, cx), Shown::Held { .. }));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds("html-frame-image").unwrap().size,
            before.size
        );
    }

    #[gpui::test]
    fn a_failure_is_kept_when_the_row_left_before_it_landed(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Err(RenderError::TimedOut));
        let gate = stub.hold();
        let (frame, cx) = frame(cx, &stub, true);
        cx.run_until_parked();
        assert_eq!(stub.calls(), 1);
        // The reader leaves: the row's task goes, with the render running.
        frame.update(cx, |frame, _| frame.rendering = None);
        drop(gate);
        cx.run_until_parked();
        // Coming back is a new row, and it doesn't run the page again.
        let renderer = stub.renderer();
        let again = cx.new(|cx| HtmlFrame::with_host(row(PATH), loader(None), true, renderer, cx));
        assert!(matches!(shown(&again, cx), Shown::Tile(Tile::Unfinished)));
        assert_eq!(stub.calls(), 1);
    }

    #[gpui::test]
    fn a_row_built_before_a_failure_sees_it_when_painted(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Err(RenderError::TimedOut));
        let (frame, cx) = frame(cx, &stub, true);
        cx.run_until_parked();
        assert_eq!(stub.calls(), 1);
        // Another row of the same page, built before it failed.
        frame.update(cx, |frame, _| {
            frame.failure = None;
            frame.picture = None;
        });
        paint(&frame, WIDE + 40.0, cx);
        assert_eq!(stub.calls(), 1, "ran the failed page again");
        assert!(matches!(shown(&frame, cx), Shown::Tile(Tile::Unfinished)));
    }

    #[gpui::test]
    fn rows_waiting_on_a_page_that_fails_dont_run_it(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Err(RenderError::TimedOut));
        let gate = stub.hold();
        let (first, cx) = frame(cx, &stub, true);
        cx.run_until_parked();
        let renderer = stub.renderer();
        let second = cx.new(|cx| HtmlFrame::with_host(row(PATH), loader(None), true, renderer, cx));
        cx.update(|window, cx| {
            let window = window.window_handle();
            let page = first.read(cx).page().clone();
            let request = RenderRequest {
                html: "<p>".into(),
                width: 100.0,
                scale: 2.0,
                theme: page_theme(cx),
                priority: PRIORITY_NEW,
                still: false,
            };
            let render = second.read(cx).renderer.clone();
            std::mem::forget(queue_render(page, request, render, window, cx));
        });
        cx.run_until_parked();
        assert_eq!(stub.calls(), 1, "one at a time");
        drop(gate);
        cx.run_until_parked();
        assert_eq!(stub.calls(), 1, "the one waiting learned it failed");
    }

    #[gpui::test]
    fn the_budget_covers_every_transcript(cx: &mut TestAppContext) {
        init(cx);
        let cx = cx.add_empty_window();
        let (mut main, mut side) = (HtmlFrames::default(), HtmlFrames::default());
        let a = insert_painted(&mut main, "a", cx);
        let c = insert_painted(&mut side, "c", cx);
        let d = insert_painted(&mut side, "d", cx);
        cx.update(|window, cx| window_drawn(window, cx));
        cx.executor().advance_clock(STALE_AFTER * 2);
        let keep = d.entity_id();
        cx.update(|_, cx| enforce_budget(Some(keep), cx));
        let total: usize = [&a, &c, &d]
            .iter()
            .map(|frame| frame.read_with(cx, |frame, _| frame.retained()))
            .sum();
        assert!(total <= BUDGET_BYTES, "{total} bytes held");
        assert!(d.read_with(cx, |frame, _| frame.retained()) > 0);
    }

    #[gpui::test]
    fn a_pass_that_ends_over_budget_comes_back(cx: &mut TestAppContext) {
        init(cx);
        let cx = cx.add_empty_window();
        let mut frames = HtmlFrames::default();
        let rows: Vec<_> = ["a", "b", "c"]
            .iter()
            .map(|row| insert_painted(&mut frames, row, cx))
            .collect();
        // The rows land while scrolling: each is young when the pass runs.
        let keep = rows[2].entity_id();
        cx.update(|window, cx| window_drawn(window, cx));
        cx.update(|_, cx| enforce_budget(Some(keep), cx));
        // Nothing else lands, and nothing draws.
        cx.executor().advance_clock(STALE_AFTER * 2);
        cx.run_until_parked();
        let total: usize = rows
            .iter()
            .map(|frame| frame.read_with(cx, |frame, _| frame.retained()))
            .sum();
        assert!(total <= BUDGET_BYTES, "{total} bytes held at idle");
        let pending = cx.update(|_, cx| cx.default_global::<PageStore>().budget_pass.is_some());
        assert!(!pending, "and that's the end of it");
    }

    #[gpui::test]
    fn a_painted_set_over_budget_keeps_no_timer_until_something_moves(cx: &mut TestAppContext) {
        init(cx);
        let cx = cx.add_empty_window();
        let mut frames = HtmlFrames::default();
        let rows: Vec<_> = ["a", "b", "c"]
            .iter()
            .map(|row| insert_painted(&mut frames, row, cx))
            .collect();
        // All on screen, and over budget. Idle costs nothing.
        cx.update(|_, cx| enforce_budget(None, cx));
        let pending = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| cx.default_global::<PageStore>().budget_pass.is_some())
        };
        assert!(!pending(cx), "a timer nothing can satisfy would spin");
        cx.executor().advance_clock(STALE_AFTER * 5);
        cx.run_until_parked();
        for frame in &rows {
            assert!(frame.read_with(cx, |frame, _| frame.retained()) > 0);
        }
        // A draw that left them out: now there's something to come back for.
        cx.update(|window, cx| window_drawn(window, cx));
        assert!(pending(cx));
        cx.executor().advance_clock(STALE_AFTER);
        cx.run_until_parked();
        let total: usize = rows
            .iter()
            .map(|frame| frame.read_with(cx, |frame, _| frame.retained()))
            .sum();
        assert!(total <= BUDGET_BYTES, "{total} bytes held");
        assert!(!pending(cx));
    }

    #[gpui::test]
    fn a_picture_clears_a_stale_read_failure(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Ok(rendered(800, 400, 200.0)));
        let gate = stub.hold();
        let (frame, cx) = frame(cx, &stub, true);
        cx.run_until_parked();
        // A read failed, and then the text came another way.
        frame.update(cx, |frame, cx| {
            frame.retry_at = Some(cx.background_executor().now() + READ_RETRY);
        });
        drop(gate);
        cx.run_until_parked();
        assert!(has_picture(&frame, cx));
        assert_eq!(frame.read_with(cx, |frame, _| frame.retry_at), None);
    }

    #[gpui::test]
    fn a_closing_window_isnt_the_pages_failure(cx: &mut TestAppContext) {
        let stub = Stub::answering(|| Err(RenderError::Failed("The window closed.".into())));
        let gate = stub.hold();
        let (_frame, cx) = frame(cx, &stub, true);
        cx.run_until_parked();
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        drop(gate);
        cx.run_until_parked();
        cx.update_global::<PageStore, _>(|store, _| {
            let page = PageRef {
                owner: "dev-a".into(),
                path: PATH.into(),
            };
            assert!(store.failed.get(&page).is_none(), "it failed nobody's page");
        });
    }

    /// §4.8: idle memory stays under 250 MiB with both caches full, a live
    /// page out of the cache, and the failed list full.
    #[test]
    fn the_caches_fit_the_idle_budget() {
        const MIB: usize = 1024 * 1024;
        let baseline = 177 * MIB;
        let failed = MAX_FAILED * 256;
        let worst = baseline + BUDGET_BYTES + TEXT_BUDGET_BYTES + HTML_PAGE_MAX_BYTES + failed;
        assert!(worst < 250 * MIB, "{} MiB", worst / MIB);
    }

    #[test]
    fn failures_are_bounded_and_the_least_recently_asked_goes() {
        let page = |n: u32| PageRef {
            owner: "d".into(),
            path: page_path(n),
        };
        let mut store = PageStore::default();
        for n in 0..MAX_FAILED as u32 {
            store.fail(page(n), Failure::Unfinished);
        }
        assert_eq!(store.failure(&page(0)), Some(Failure::Unfinished));
        store.fail(page(99_999), Failure::Unfinished);
        assert_eq!(store.failed.len(), MAX_FAILED);
        assert!(store.failure(&page(0)).is_some(), "it was just asked about");
        assert!(store.failure(&page(1)).is_none(), "the oldest went");
    }

    /// Requests a frame sends, answered by hand.
    struct Wire {
        runtime: tokio::runtime::Runtime,
        requests: tokio::sync::mpsc::Receiver<String>,
        replies: tokio::sync::mpsc::Sender<String>,
    }

    impl Wire {
        fn new() -> (Self, EngineHandle) {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let (out, requests) = tokio::sync::mpsc::channel(16);
            let (replies, inbound) = tokio::sync::mpsc::channel(16);
            let engine = {
                let _guard = runtime.enter();
                EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound))
            };
            (
                Self {
                    runtime,
                    requests,
                    replies,
                },
                engine,
            )
        }

        fn next(&mut self, cx: &mut VisualTestContext) -> Option<serde_json::Value> {
            cx.run_until_parked();
            let text = self.requests.try_recv().ok()?;
            Some(serde_json::from_str(&text).unwrap())
        }

        fn reply(&self, frame: serde_json::Value, cx: &mut VisualTestContext) {
            let replies = self.replies.clone();
            self.runtime.block_on(async move {
                replies.send(frame.to_string()).await.unwrap();
                tokio::task::yield_now().await;
            });
            cx.run_until_parked();
        }

        /// A chunk of a file that goes on.
        fn more(
            &self,
            request: &serde_json::Value,
            data: &str,
            next: u64,
            cx: &mut VisualTestContext,
        ) {
            self.reply(
                serde_json::json!({
                    "id": request["id"],
                    "ok": {
                        "name": "x", "mimeType": "application/octet-stream", "data": data,
                        "done": false, "nextOffset": next,
                    },
                }),
                cx,
            );
        }

        fn chunk(&self, request: &serde_json::Value, bytes: &[u8], cx: &mut VisualTestContext) {
            let data = base64::engine::general_purpose::STANDARD.encode(bytes);
            self.reply(
                serde_json::json!({
                    "id": request["id"],
                    "ok": {
                        "name": "h1-page.html",
                        // What the engine really says of a page.
                        "mimeType": "application/octet-stream",
                        "data": data,
                        "done": true,
                        "nextOffset": bytes.len(),
                    },
                }),
                cx,
            );
        }
    }

    fn wired<'a>(
        cx: &'a mut TestAppContext,
        path: &str,
        stub: &Rc<Stub>,
        engine: EngineHandle,
    ) -> (Entity<HtmlFrame>, &'a mut VisualTestContext) {
        init(cx);
        let renderer = stub.renderer();
        let row = row(path);
        hosted(cx, move |cx| {
            HtmlFrame::with_host(row, loader(Some(engine)), true, renderer, cx)
        })
    }

    #[gpui::test]
    fn a_big_file_stops_being_read_at_the_page_limit(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        let stub = Stub::answering(|| panic!("never rendered"));
        let (frame, cx) = wired(cx, &page_path(1), &stub, engine);
        let chunk = base64::engine::general_purpose::STANDARD.encode(vec![b'x'; 45_000]);
        let mut chunks = 0;
        while let Some(read) = wire.next(cx) {
            chunks += 1;
            assert!(chunks <= 94, "still reading past 4 MiB");
            wire.more(&read, &chunk, chunks * 45_000, cx);
        }
        assert_eq!(chunks, 94, "and not before it");
        assert_eq!(stub.calls(), 0);
        assert!(matches!(
            shown(&frame, cx),
            Shown::Tile(Tile::Refused(PageRefused::TooLarge))
        ));
    }

    #[gpui::test]
    fn a_page_at_the_limit_reads_whole(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        let stub = Stub::answering(|| Ok(rendered(800, 400, 200.0)));
        let (frame, cx) = wired(cx, &page_path(2), &stub, engine);
        let bytes = vec![b'x'; HTML_PAGE_MAX_BYTES];
        let mut offset = 0;
        loop {
            let read = wire.next(cx).expect("a read");
            let end = (offset + 45_000).min(bytes.len());
            if end == bytes.len() {
                wire.chunk(&read, &bytes[offset..end], cx);
                break;
            }
            let data = base64::engine::general_purpose::STANDARD.encode(&bytes[offset..end]);
            wire.more(&read, &data, end as u64, cx);
            offset = end;
        }
        assert!(has_picture(&frame, cx));
    }

    #[gpui::test]
    fn a_slow_drip_runs_out_of_time(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        let stub = Stub::answering(|| panic!("never rendered"));
        let (frame, cx) = wired(cx, &page_path(3), &stub, engine);
        let mut offset = 0;
        // Each chunk beats the chunk timeout; the whole never ends.
        for _ in 0..4 {
            let read = wire.next(cx).expect("still reading");
            offset += 3;
            wire.more(&read, "eHh4", offset, cx);
            cx.executor()
                .advance_clock(READ_CHUNK_TIMEOUT - Duration::from_secs(5));
        }
        // The call under way when the time ran out gets no answer, and any
        // that arrives starts nothing.
        let late = wire.next(cx).expect("the last call");
        wire.more(&late, "eHh4", offset + 3, cx);
        assert!(wire.next(cx).is_none(), "past the deadline");
        assert!(matches!(shown(&frame, cx), Shown::Tile(Tile::Unreachable)));
        // It took a slot for a minute, so it doesn't get one straight back.
        cx.executor().advance_clock(READ_RETRY);
        paint(&frame, WIDE + 1.0, cx);
        assert!(wire.next(cx).is_none());
        cx.executor().advance_clock(READ_RETRY_STALLED);
        paint(&frame, WIDE + 2.0, cx);
        assert!(wire.next(cx).is_some(), "and then it does");
    }

    #[gpui::test]
    fn two_rows_on_a_page_read_it_once_and_both_get_it(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        let stub = Stub::answering(|| Ok(rendered(800, 400, 200.0)));
        let (first, cx) = wired(cx, &page_path(4), &stub, engine.clone());
        let renderer = stub.renderer();
        let second = cx.new(|cx| {
            let row = row(&page_path(4));
            HtmlFrame::with_host(row, loader(Some(engine)), true, renderer, cx)
        });
        let read = wire.next(cx).expect("a read");
        second.update(cx, |frame, cx| frame.read(cx));
        assert!(wire.next(cx).is_none(), "the same file was read twice");
        wire.chunk(&read, b"<p>once</p>", cx);
        assert!(has_picture(&first, cx));
        assert!(second.read_with(cx, |frame, _| frame.reading.is_none()));
    }

    #[gpui::test]
    fn at_most_three_files_are_read_at_once(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        let stub = Stub::answering(|| Ok(rendered(800, 400, 200.0)));
        let (first, cx) = wired(cx, &page_path(10), &stub, engine.clone());
        let others: Vec<_> = (11..15)
            .map(|n| {
                let (engine, renderer) = (engine.clone(), stub.renderer());
                cx.new(|cx| {
                    let row = row(&page_path(n));
                    HtmlFrame::with_host(row, loader(Some(engine)), true, renderer, cx)
                })
            })
            .collect();
        for frame in &others {
            frame.update(cx, |frame, cx| frame.read(cx));
        }
        let reads: Vec<_> = std::iter::from_fn(|| wire.next(cx)).collect();
        assert_eq!(reads.len(), MAX_READS, "{reads:?}");
        // One ends, and the next in line starts.
        wire.chunk(&reads[0], b"<p>a</p>", cx);
        assert!(wire.next(cx).is_some());
        assert!(wire.next(cx).is_none());
        drop((first, others));
    }

    #[gpui::test]
    fn a_row_that_scrolled_away_stops_reading(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        let stub = Stub::answering(|| panic!("never rendered"));
        let (frame, cx) = wired(cx, &page_path(5), &stub, engine);
        let read = wire.next(cx).expect("a read");
        // The transcript draws on without this row.
        cx.update(|window, cx| window_drawn(window, cx));
        cx.executor().advance_clock(STALE_AFTER * 2);
        cx.run_until_parked();
        assert!(frame.read_with(cx, |frame, _| frame.reading.is_none()));
        wire.more(&read, "eHh4", 3, cx);
        cx.executor().advance_clock(READ_WATCH * 2);
        cx.run_until_parked();
        assert!(
            wire.next(cx).is_none(),
            "kept reading for a row nobody sees"
        );
    }

    #[gpui::test]
    fn the_rows_read_goes_to_the_renderer_whatever_mime_it_reports(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        let stub = Stub::answering(|| Ok(rendered(800, 400, 200.0)));
        let (frame, cx) = wired(cx, PATH, &stub, engine);
        let read = wire.next(cx).expect("a read");
        assert_eq!(read["method"], "ReadAttachmentChunk");
        assert_eq!(read["params"]["path"], PATH);
        assert!(read["params"].get("targetDeviceId").is_none());
        assert_eq!(stub.calls(), 0, "nothing renders before the read");
        wire.chunk(&read, b"<p>hello</p>", cx);
        assert!(has_picture(&frame, cx));
        assert_eq!(stub.calls(), 1);
    }

    #[gpui::test]
    fn a_path_that_isnt_a_page_reads_nothing_and_renders_nothing(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        let stub = Stub::answering(|| panic!("never rendered"));
        let (frame, cx) = wired(cx, "/u/id_rsa", &stub, engine);
        assert!(wire.next(cx).is_none(), "no read at all");
        paint(&frame, WIDE, cx);
        assert_eq!(stub.calls(), 0);
        assert!(matches!(
            shown(&frame, cx),
            Shown::Tile(Tile::Refused(PageRefused::NotAPage))
        ));
    }

    #[gpui::test]
    fn the_pane_can_only_read_a_page_either(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        init(cx);
        let cx = cx.add_empty_window();
        let page = PageRef {
            owner: "dev-a".into(),
            path: "/u/notes.txt".into(),
        };
        let text = cx.update(|_, cx| page_text(page, loader(Some(engine)), cx));
        assert!(wire.next(cx).is_none());
        assert_eq!(
            futures::FutureExt::now_or_never(text),
            Some(Err(ReadError::Refused(PageRefused::NotAPage)))
        );
    }

    #[gpui::test]
    fn a_file_over_the_limit_never_reaches_the_renderer(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        let stub = Stub::answering(|| panic!("never rendered"));
        let path = &page_path(6);
        let (frame, cx) = wired(cx, path, &stub, engine.clone());
        let read = wire.next(cx).expect("a read");
        wire.chunk(&read, &vec![b'x'; HTML_PAGE_MAX_BYTES + 1], cx);
        assert_eq!(stub.calls(), 0);
        assert!(matches!(
            shown(&frame, cx),
            Shown::Tile(Tile::Refused(PageRefused::TooLarge))
        ));
        // Remembered: another row for it doesn't read 4 MiB again.
        let renderer = stub.renderer();
        let again =
            cx.new(|cx| HtmlFrame::with_host(row(path), loader(Some(engine)), true, renderer, cx));
        assert!(matches!(
            shown(&again, cx),
            Shown::Tile(Tile::Refused(PageRefused::TooLarge))
        ));
        assert!(wire.next(cx).is_none());
    }

    #[gpui::test]
    fn a_file_that_isnt_text_never_reaches_the_renderer(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        let stub = Stub::answering(|| panic!("never rendered"));
        let (frame, cx) = wired(cx, &page_path(7), &stub, engine);
        let read = wire.next(cx).expect("a read");
        wire.chunk(&read, &[0xff, 0xfe, 0x00], cx);
        assert!(matches!(
            shown(&frame, cx),
            Shown::Tile(Tile::Refused(PageRefused::NotText))
        ));
    }

    #[gpui::test]
    fn an_offline_owner_is_a_tile_retried_when_painted_later(cx: &mut TestAppContext) {
        let (mut wire, engine) = Wire::new();
        let _guard = wire.runtime.enter();
        let stub = Stub::answering(|| Ok(rendered(800, 400, 200.0)));
        let (frame, cx) = wired(cx, &page_path(8), &stub, engine);
        frame.update(cx, |frame, _| {
            frame.row.page.owner = "dev-b".into();
            frame.row.device = Some("Mac mini".into());
        });
        let read = wire.next(cx).expect("a read");
        wire.reply(
            serde_json::json!({ "id": read["id"], "err": "offline" }),
            cx,
        );
        let tile = shown(&frame, cx);
        assert!(matches!(tile, Shown::Tile(Tile::Unreachable)));
        let (heading, detail, _) =
            frame.read_with(cx, |frame, _| frame.tile_text(Tile::Unreachable));
        assert_eq!(heading, "Page unavailable");
        assert_eq!(detail, "Mac mini is offline");
        // Painted straight away: not yet, or every frame would be a read.
        paint(&frame, WIDE, cx);
        assert!(wire.next(cx).is_none());
        cx.executor().advance_clock(READ_RETRY);
        paint(&frame, WIDE, cx);
        let read = wire.next(cx).expect("read again");
        assert_eq!(read["params"]["targetDeviceId"], "dev-b");
        assert!(
            matches!(shown(&frame, cx), Shown::Tile(Tile::Unreachable)),
            "the tile stays through the retry, so the row doesn't move"
        );
        wire.chunk(&read, b"<p>back</p>", cx);
        paint(&frame, WIDE, cx);
        assert!(has_picture(&frame, cx));
    }
}
