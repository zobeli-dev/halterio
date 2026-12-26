//! Animated wallpapers: GIF, APNG and animated WebP everywhere, and short
//! videos on macOS.
//!
//! A playing artwork owns one producer thread that decodes, scales and applies
//! the effect off the UI thread into a two-frame queue. A full queue parks the
//! thread, so a wallpaper nobody is looking at costs no CPU. A loop that fits
//! [`CACHE_BUDGET`] is kept after its first pass and replays from memory with
//! no decoding at all; a longer one keeps streaming and hands each retired
//! frame back to the GPU atlas.
//!
//! Redraws follow the artwork's own frame times, capped at [`MIN_FRAME`],
//! through one shared timer — never the display's refresh rate. Each paint
//! re-arms its view's next redraw, so an unmounted wallpaper simply stops.

use gpui::{App, EntityId, Global, RenderImage, Task};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Longest edge of a decoded frame. The hero is soft and faded; past this the
/// extra pixels cost decode time and memory without showing.
pub(crate) const MAX_EDGE: u32 = 1280;

/// Frames shorter than this are folded into the next one (about 30 fps).
pub(crate) const MIN_FRAME: Duration = Duration::from_millis(33);

/// A whole loop up to this many decoded bytes replays from memory.
pub(crate) const CACHE_BUDGET: usize = 64 << 20;

/// Decoded frames waiting ahead of the one on screen.
const QUEUE: usize = 2;

/// A poll after a gap this long resumes where playback paused instead of
/// skipping ahead (the window was hidden, inactive or showing a chat).
const RESUME_GAP: Duration = Duration::from_millis(250);

/// Retry interval while the producer hasn't delivered the next frame yet.
const STALL_RETRY: Duration = Duration::from_millis(16);

/// A decoded frame. Video arrives in GPUI's BGRA order already; keeping the
/// order alongside the pixels saves the plain (no effect) path two full-frame
/// conversions.
pub(crate) struct Pixels {
    pub image: image::RgbaImage,
    pub bgra: bool,
}

impl Pixels {
    pub(crate) fn rgba(image: image::RgbaImage) -> Self {
        Self { image, bgra: false }
    }

    pub(crate) fn into_bgra(mut self) -> image::RgbaImage {
        if !self.bgra {
            swap_red_blue(&mut self.image);
        }
        self.image
    }

    pub(crate) fn into_rgba(mut self) -> image::RgbaImage {
        if self.bgra {
            swap_red_blue(&mut self.image);
        }
        self.image
    }
}

fn swap_red_blue(image: &mut image::RgbaImage) {
    for pixel in image.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
}

/// The source of an animated wallpaper.
#[derive(Clone)]
pub(crate) enum Motion {
    Image {
        bytes: Arc<[u8]>,
        format: image::ImageFormat,
    },
    #[cfg(target_os = "macos")]
    Video { path: std::path::PathBuf },
}

impl std::fmt::Debug for Motion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Image { bytes, format } => f
                .debug_struct("Image")
                .field("bytes", &bytes.len())
                .field("format", format)
                .finish(),
            #[cfg(target_os = "macos")]
            Self::Video { path } => f.debug_struct("Video").field("path", path).finish(),
        }
    }
}

impl Motion {
    /// `Some` only for an image with more than one frame. A single-frame GIF
    /// or a plain PNG stays a still wallpaper with no player at all.
    pub(crate) fn from_image_bytes(bytes: &[u8]) -> Option<Self> {
        let format = image::guess_format(bytes).ok()?;
        let mut frames = 0;
        for_each_image_frame(bytes, format, &mut |_, _| {
            frames += 1;
            frames < 2
        })
        .ok()?;
        (frames > 1).then(|| Self::Image {
            bytes: Arc::from(bytes),
            format,
        })
    }

    /// Calls `frame` with every frame of one pass, in order, until it returns
    /// false. Errors only when no pass can be decoded at all.
    fn for_each_frame(
        &self,
        frame: &mut dyn FnMut(Pixels, Duration) -> bool,
    ) -> Result<(), String> {
        match self {
            Self::Image { bytes, format } => {
                for_each_image_frame(bytes, *format, frame).map_err(|error| error.to_string())
            }
            #[cfg(target_os = "macos")]
            Self::Video { path } => {
                crate::new_thread_background_video::for_each_frame(path, MAX_EDGE, MIN_FRAME, frame)
            }
        }
    }
}

fn for_each_image_frame(
    bytes: &[u8],
    format: image::ImageFormat,
    frame: &mut dyn FnMut(Pixels, Duration) -> bool,
) -> image::ImageResult<()> {
    use image::AnimationDecoder;
    let cursor = std::io::Cursor::new(bytes);
    let frames = match format {
        image::ImageFormat::Gif => image::codecs::gif::GifDecoder::new(cursor)?.into_frames(),
        image::ImageFormat::WebP => {
            let decoder = image::codecs::webp::WebPDecoder::new(cursor)?;
            if !decoder.has_animation() {
                return Ok(());
            }
            decoder.into_frames()
        }
        image::ImageFormat::Png => {
            let decoder = image::codecs::png::PngDecoder::new(cursor)?;
            if !decoder.is_apng()? {
                return Ok(());
            }
            decoder.apng()?.into_frames()
        }
        _ => return Ok(()),
    };
    for decoded in frames {
        let decoded = decoded?;
        let delay = Duration::from(decoded.delay());
        if !frame(Pixels::rgba(decoded.into_buffer()), delay) {
            break;
        }
    }
    Ok(())
}

/// Browsers show GIF delays of 10 ms or less as 100 ms; so does this, so a
/// wallpaper plays at the speed its author saw.
pub(crate) fn normalized_delay(delay: Duration) -> Duration {
    if delay <= Duration::from_millis(10) {
        Duration::from_millis(100)
    } else {
        delay
    }
}

/// Scale a frame down to [`MAX_EDGE`]; smaller frames pass through untouched.
/// Channel order doesn't matter to the box filter.
pub(crate) fn fit(frame: image::RgbaImage) -> image::RgbaImage {
    let (width, height) = frame.dimensions();
    let edge = width.max(height);
    if edge <= MAX_EDGE || width == 0 || height == 0 {
        return frame;
    }
    let scale = MAX_EDGE as f32 / edge as f32;
    let target = |side: u32| ((side as f32 * scale).round() as u32).max(1);
    image::imageops::thumbnail(&frame, target(width), target(height))
}

enum Message {
    Frame(Arc<RenderImage>, Duration),
    /// One pass ended. `complete` means the producer sent the whole first pass
    /// within budget and has exited: the receiver replays its copy from now on.
    Loop {
        complete: bool,
    },
}

pub(crate) type Render = Arc<dyn Fn(Pixels) -> Arc<RenderImage> + Send + Sync>;

fn image_bytes(image: &RenderImage) -> usize {
    let size = image.size(0);
    size.width.0 as usize * size.height.0 as usize * 4
}

fn produce(motion: Motion, render: Render, frames: SyncSender<Message>) {
    let mut first_pass = true;
    let mut carry = Duration::ZERO;
    loop {
        let mut bytes = 0usize;
        let mut sent = 0usize;
        let mut open = true;
        let decoded = motion.for_each_frame(&mut |frame, delay| {
            // Fold frames faster than the cap into the next one, keeping the
            // pass's total length.
            let delay = normalized_delay(delay) + std::mem::take(&mut carry);
            if delay < MIN_FRAME {
                carry = delay;
                return true;
            }
            let image = render(Pixels {
                image: fit(frame.image),
                bgra: frame.bgra,
            });
            bytes = bytes.saturating_add(image_bytes(&image));
            sent += 1;
            open = frames.send(Message::Frame(image, delay)).is_ok();
            open
        });
        if let Err(error) = &decoded {
            tracing::warn!("animated wallpaper decode stopped: {error}");
        }
        if !open || sent == 0 {
            return;
        }
        let complete = first_pass && bytes <= CACHE_BUDGET;
        if frames.send(Message::Loop { complete }).is_err() || complete {
            return;
        }
        first_pass = false;
    }
}

/// Frames retired from playback, dropped from every window's atlas at the next
/// opportunity with an `App` (a `Drop` impl has none).
static RETIRED: Mutex<Vec<Arc<RenderImage>>> = Mutex::new(Vec::new());

fn retire(images: impl IntoIterator<Item = Arc<RenderImage>>) {
    if let Ok(mut retired) = RETIRED.lock() {
        retired.extend(images);
    }
}

/// Hand retired frames back to the atlas once the current draw has finished.
pub(crate) fn flush_retired(cx: &mut App) {
    let images = RETIRED
        .lock()
        .map(|mut retired| std::mem::take(&mut *retired))
        .unwrap_or_default();
    if images.is_empty() {
        return;
    }
    cx.defer(move |cx| {
        for image in images {
            cx.drop_image(image, None);
        }
    });
}

struct Shown {
    image: Arc<RenderImage>,
    delay: Duration,
    since: Instant,
}

/// The UI side of one playing artwork. Every window and view painting it
/// shares this one timeline.
pub(crate) struct Player {
    frames: Option<Receiver<Message>>,
    shown: Option<Shown>,
    /// The first pass, kept while it stays within budget.
    cache: Vec<(Arc<RenderImage>, Duration)>,
    cache_bytes: usize,
    caching: bool,
    /// Next cache index once the first pass replays from memory.
    replay: Option<usize>,
    last_poll: Option<Instant>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player")
            .field("cached", &self.cache.len())
            .field("replaying", &self.replay.is_some())
            .finish()
    }
}

impl Player {
    pub(crate) fn start(motion: Motion, render: Render) -> Self {
        let (sender, frames) = sync_channel(QUEUE);
        let spawned = std::thread::Builder::new()
            .name("halterio-wallpaper".into())
            .spawn(move || produce(motion, render, sender));
        if let Err(error) = spawned {
            tracing::warn!("couldn’t start the animated wallpaper: {error}");
        }
        Self {
            frames: Some(frames),
            shown: None,
            cache: Vec::new(),
            cache_bytes: 0,
            caching: true,
            replay: None,
            last_poll: None,
        }
    }

    /// The frame on screen, without advancing (a paused or inactive window).
    pub(crate) fn current(&self) -> Option<Arc<RenderImage>> {
        self.shown.as_ref().map(|shown| shown.image.clone())
    }

    /// Advance to the frame due at `now`. Returns it with the instant the next
    /// frame is due, or `None` until the first frame has been decoded.
    pub(crate) fn poll(&mut self, now: Instant) -> Option<(Arc<RenderImage>, Instant)> {
        if let (Some(last), Some(shown)) = (self.last_poll, self.shown.as_mut())
            && now.saturating_duration_since(last) > RESUME_GAP
        {
            // Resume where playback paused; the frame gets its full time.
            shown.since = now;
        }
        self.last_poll = Some(now);
        loop {
            let due = self
                .shown
                .as_ref()
                .map_or(now, |shown| shown.since + shown.delay);
            if due > now {
                break;
            }
            let Some((image, delay)) = self.next_frame() else {
                break;
            };
            // Keep exact cadence while on time; a producer that fell well
            // behind restarts the clock rather than racing to catch up.
            let since = if self.shown.is_none() || now.saturating_duration_since(due) > delay {
                now
            } else {
                due
            };
            if let Some(old) = self.shown.replace(Shown {
                image,
                delay,
                since,
            }) && !self
                .cache
                .iter()
                .any(|(kept, _)| Arc::ptr_eq(kept, &old.image))
            {
                retire([old.image]);
            }
        }
        let shown = self.shown.as_ref()?;
        let due = shown.since + shown.delay;
        let next = if due > now { due } else { now + STALL_RETRY };
        Some((shown.image.clone(), next))
    }

    fn next_frame(&mut self) -> Option<(Arc<RenderImage>, Duration)> {
        if let Some(index) = self.replay {
            let (image, delay) = self.cache.get(index)?.clone();
            self.replay = Some((index + 1) % self.cache.len());
            return Some((image, delay));
        }
        loop {
            let message = match self.frames.as_ref()?.try_recv() {
                Ok(message) => message,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    // The producer failed mid-pass: hold the last frame.
                    self.frames = None;
                    return None;
                }
            };
            match message {
                Message::Frame(image, delay) => {
                    if self.caching {
                        self.cache_bytes = self.cache_bytes.saturating_add(image_bytes(&image));
                        if self.cache_bytes <= CACHE_BUDGET {
                            self.cache.push((image.clone(), delay));
                        } else {
                            self.stop_caching();
                        }
                    }
                    return Some((image, delay));
                }
                Message::Loop { complete } => {
                    if complete && self.caching && !self.cache.is_empty() {
                        self.frames = None;
                        self.replay = Some(0);
                        return self.next_frame();
                    }
                    self.stop_caching();
                }
            }
        }
    }

    fn stop_caching(&mut self) {
        self.caching = false;
        let shown = self.shown.as_ref().map(|shown| shown.image.clone());
        retire(
            std::mem::take(&mut self.cache)
                .into_iter()
                .map(|(image, _)| image)
                .filter(|image| {
                    !shown
                        .as_ref()
                        .is_some_and(|shown| Arc::ptr_eq(shown, image))
                }),
        );
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // Dropping the receiver ends the producer at its next send.
        self.frames = None;
        let shown = self.shown.take().map(|shown| shown.image);
        let cached = std::mem::take(&mut self.cache)
            .into_iter()
            .map(|(image, _)| image);
        let mut images: Vec<_> = cached.collect();
        if let Some(shown) = shown
            && !images.iter().any(|image| Arc::ptr_eq(image, &shown))
        {
            images.push(shown);
        }
        retire(images);
    }
}

/// An empty view a host renders and hands to [`schedule`] instead of itself.
/// Its notification dirties the host for the next frame without firing the
/// host's own observers (the sidebar and transcript follow the shell's).
pub(crate) struct WallpaperTick;

impl gpui::Render for WallpaperTick {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::Styled;
        gpui::div().absolute().size_0()
    }
}

/// One timer for every view showing an animated wallpaper.
#[derive(Default)]
struct RedrawClock {
    due: HashMap<EntityId, Instant>,
    wake_at: Option<Instant>,
    task: Option<Task<()>>,
}

impl Global for RedrawClock {}

/// Redraw `view` at `at`. Leases are one-shot: the view's next paint re-arms
/// it, so a view that stops painting the wallpaper stops being woken.
pub(crate) fn schedule(view: EntityId, at: Instant, cx: &mut App) {
    let clock = cx.default_global::<RedrawClock>();
    clock
        .due
        .entry(view)
        .and_modify(|due| *due = (*due).min(at))
        .or_insert(at);
    if clock.task.is_some() && clock.wake_at.is_some_and(|wake| wake <= at) {
        return;
    }
    arm(at, cx);
}

fn arm(at: Instant, cx: &mut App) {
    let task = cx.spawn(async move |cx| {
        let delay = at.saturating_duration_since(Instant::now());
        cx.background_executor().timer(delay).await;
        cx.update(fire);
    });
    let clock = cx.default_global::<RedrawClock>();
    clock.wake_at = Some(at);
    clock.task = Some(task);
}

fn fire(cx: &mut App) {
    let clock = cx.default_global::<RedrawClock>();
    // A timer's wakeup can land a hair early; anything due within a
    // millisecond draws in this frame rather than scheduling another.
    let now = Instant::now() + Duration::from_millis(1);
    let ready: Vec<EntityId> = clock
        .due
        .iter()
        .filter(|(_, due)| **due <= now)
        .map(|(view, _)| *view)
        .collect();
    clock.due.retain(|_, due| *due > now);
    let next = clock.due.values().min().copied();
    clock.wake_at = None;
    // The finishing task drops its own handle here; it has nothing left to do.
    let finished = clock.task.take();
    if let Some(next) = next {
        arm(next, cx);
    }
    for view in ready {
        cx.notify(view);
    }
    drop(finished);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gif(frames: &[(u8, u16)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            encoder
                .set_repeat(image::codecs::gif::Repeat::Infinite)
                .unwrap();
            for (shade, delay_ms) in frames {
                let buffer = image::RgbaImage::from_pixel(8, 6, image::Rgba([*shade, 0, 0, 255]));
                encoder
                    .encode_frame(image::Frame::from_parts(
                        buffer,
                        0,
                        0,
                        image::Delay::from_numer_denom_ms(*delay_ms as u32, 1),
                    ))
                    .unwrap();
            }
        }
        bytes
    }

    fn render() -> Render {
        Arc::new(|frame: Pixels| Arc::new(RenderImage::new([image::Frame::new(frame.image)])))
    }

    fn first_pixel(image: &RenderImage) -> u8 {
        image.as_bytes(0).unwrap()[0]
    }

    fn wait_for_frame(player: &mut Player, now: Instant) -> (Arc<RenderImage>, Instant) {
        for _ in 0..500 {
            if let Some(polled) = player.poll(now) {
                return polled;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("no frame decoded");
    }

    #[test]
    fn single_frame_and_still_images_have_no_motion() {
        assert!(Motion::from_image_bytes(&gif(&[(10, 100)])).is_none());
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(Motion::from_image_bytes(&png).is_none());
        assert!(Motion::from_image_bytes(b"not an image").is_none());
        assert!(Motion::from_image_bytes(&gif(&[(10, 100), (20, 100)])).is_some());
    }

    #[test]
    fn delays_follow_browsers_and_large_frames_are_scaled_down() {
        assert_eq!(normalized_delay(Duration::ZERO), Duration::from_millis(100));
        assert_eq!(
            normalized_delay(Duration::from_millis(10)),
            Duration::from_millis(100)
        );
        assert_eq!(
            normalized_delay(Duration::from_millis(40)),
            Duration::from_millis(40)
        );
        let large = fit(image::RgbaImage::new(2560, 1080));
        assert_eq!(large.dimensions(), (MAX_EDGE, 540));
        let small = fit(image::RgbaImage::new(320, 200));
        assert_eq!(small.dimensions(), (320, 200));
    }

    #[test]
    fn plays_in_order_on_its_own_timing_then_replays_from_memory() {
        let motion = Motion::from_image_bytes(&gif(&[(10, 100), (20, 50), (30, 200)])).unwrap();
        let mut player = Player::start(motion, render());
        let start = Instant::now();
        let (first, due) = wait_for_frame(&mut player, start);
        assert_eq!(first_pixel(&first), 10);
        assert_eq!(due, start + Duration::from_millis(100));
        // Not due yet: the same frame and the same deadline.
        let (same, again) = player.poll(start + Duration::from_millis(60)).unwrap();
        assert!(Arc::ptr_eq(&same, &first));
        assert_eq!(again, due);

        let mut shades = vec![10];
        let (mut shown, mut at) = (first, due);
        for _ in 0..5 {
            (shown, at) = advance(&mut player, at, &shown);
            shades.push(first_pixel(&shown));
        }
        assert_eq!(shades, [10, 20, 30, 10, 20, 30]);
        // The whole pass fit the budget, so the producer has exited and the
        // second pass came from memory.
        assert!(player.replay.is_some());
        assert!(player.frames.is_none());
        assert_eq!(player.cache.len(), 3);
    }

    /// Poll at `at` until the producer has delivered the frame after `from`.
    fn advance(
        player: &mut Player,
        at: Instant,
        from: &Arc<RenderImage>,
    ) -> (Arc<RenderImage>, Instant) {
        for _ in 0..500 {
            let polled = player.poll(at).unwrap();
            if !Arc::ptr_eq(&polled.0, from) {
                return polled;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("the next frame never arrived");
    }

    #[test]
    fn fast_frames_fold_into_the_next_at_the_frame_cap() {
        // 20 ms frames (50 fps) play at half the frames, each twice as long.
        let motion =
            Motion::from_image_bytes(&gif(&[(10, 20), (20, 20), (30, 20), (40, 20)])).unwrap();
        let mut player = Player::start(motion, render());
        let start = Instant::now();
        let (first, due) = wait_for_frame(&mut player, start);
        assert_eq!(first_pixel(&first), 20);
        assert_eq!(due - start, Duration::from_millis(40));
        let (second, _) = advance(&mut player, due, &first);
        assert_eq!(first_pixel(&second), 40);
    }

    #[test]
    fn a_long_pause_resumes_on_the_same_frame() {
        let motion = Motion::from_image_bytes(&gif(&[(10, 100), (20, 100)])).unwrap();
        let mut player = Player::start(motion, render());
        let start = Instant::now();
        let (first, _) = wait_for_frame(&mut player, start);
        let later = start + Duration::from_secs(5);
        let (resumed, due) = player.poll(later).unwrap();
        assert!(Arc::ptr_eq(&resumed, &first));
        assert_eq!(due, later + Duration::from_millis(100));
    }

    #[test]
    fn dropping_a_player_retires_its_frames_and_stops_the_producer() {
        let motion = Motion::from_image_bytes(&gif(&[(10, 100), (20, 100)])).unwrap();
        let mut player = Player::start(motion, render());
        let (first, _) = wait_for_frame(&mut player, Instant::now());
        RETIRED.lock().unwrap().clear();
        drop(player);
        let retired = std::mem::take(&mut *RETIRED.lock().unwrap());
        assert!(retired.iter().any(|image| Arc::ptr_eq(image, &first)));
    }
}
