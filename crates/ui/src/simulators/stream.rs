//! One simulator's live screen and input, straight from the hub on loopback
//! (the engine hands the viewport its origin and token). The two vendored
//! streaming servers speak different protocols, as in t3code's stream
//! client:
//!
//! - iOS (serve-sim): video is length-prefixed H.264 (`/helper/<udid>/
//!   stream.avcc`), decoded in hardware by VideoToolbox, as t3code decodes it
//!   with WebCodecs; an MJPEG body (`stream.mjpeg`) is the fallback. Input is a binary WebSocket (`/helper/ws`) of tagged JSON: `0x03`
//!   touch, `0x04` button, `0x06` HID key, `0x07` orientation. The helper
//!   answers `0x83` once it admits input and `0x82` with the screen config.
//! - Android (serve-emu): one WebSocket (`/ws?frame-meta=1`) carries
//!   SEMU-framed H.264 (decoded here with OpenH264) and JSON gestures.
//!
//! Everything runs on the Tokio runtime; decoded frames reach the UI as
//! ready-to-paint BGRA images through a watch channel, so a slow paint only
//! ever skips frames.

use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt as _, StreamExt as _};
use gpui::RenderImage;
use halterio_engine::simulators::{HubEndpoint, SimulatorPlatform, url_encode};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest as _};
use tokio_util::sync::CancellationToken;

const RETRY_DELAY: Duration = Duration::from_secs(1);
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(20);
const SEMU_MAGIC: u32 = 0x5345_4d55;
const SEMU_HEADER: usize = 16;
// serve-emu (expo-device-hub 0.15.3, input.js) accepts at most 300 UTF-8
// bytes of text per packet.
const ANDROID_MAX_TEXT_BYTES: usize = 300;

const IOS_TOUCH: u8 = 0x03;
const IOS_BUTTON: u8 = 0x04;
const IOS_KEY: u8 = 0x06;
const IOS_ORIENTATION: u8 = 0x07;
/// HID scroll, `{dx, dy, x, y}` as fractions of the screen (DOM wheel signs).
const IOS_SCROLL: u8 = 0x0b;
const IOS_SCREEN_CONFIG: u8 = 0x82;
const IOS_INPUT_ADMITTED: u8 = 0x83;

#[derive(Debug, Clone, PartialEq)]
pub enum StreamStatus {
    Connecting(Option<String>),
    Streaming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    PortraitUpsideDown,
    LandscapeLeft,
    LandscapeRight,
}

impl Orientation {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "portrait" => Self::Portrait,
            "portrait_upside_down" => Self::PortraitUpsideDown,
            "landscape_left" => Self::LandscapeLeft,
            "landscape_right" => Self::LandscapeRight,
            _ => return None,
        })
    }

    fn wire(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::PortraitUpsideDown => "portrait_upside_down",
            Self::LandscapeLeft => "landscape_left",
            Self::LandscapeRight => "landscape_right",
        }
    }

    /// The next orientation clockwise, as the simulator's rotate. iPhones
    /// skip upside down: iOS turns them straight back, and the cycle would
    /// stick there, as the device reports its old orientation again.
    fn next(self, upside_down: bool) -> Self {
        match self {
            Self::Portrait => Self::LandscapeLeft,
            Self::LandscapeLeft if upside_down => Self::PortraitUpsideDown,
            Self::LandscapeLeft | Self::PortraitUpsideDown => Self::LandscapeRight,
            Self::LandscapeRight => Self::Portrait,
        }
    }
}

/// The iOS helper's screen config (`0x82`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub width: f32,
    pub height: f32,
    pub orientation: Orientation,
}

/// How the viewer turns the hub's picture upright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    None,
    Clockwise,
    CounterClockwise,
    Half,
}

/// serve-sim streams the raw portrait framebuffer in every orientation; the
/// viewer turns it (t3code's device viewer rotates its video the same way).
pub fn ios_rotation(screen: Option<Screen>) -> Rotation {
    match screen {
        Some(screen) if screen.width <= screen.height => match screen.orientation {
            Orientation::LandscapeLeft => Rotation::Clockwise,
            Orientation::LandscapeRight => Rotation::CounterClockwise,
            Orientation::PortraitUpsideDown => Rotation::Half,
            Orientation::Portrait => Rotation::None,
        },
        _ => Rotation::None,
    }
}

#[derive(Clone)]
pub enum Pixels {
    Image(Arc<RenderImage>),
    /// A hardware-decoded picture GPUI paints without a copy.
    #[cfg(target_os = "macos")]
    Surface(super::videotoolbox::Picture),
    /// Shown by the native screen layer, which the decoder feeds directly;
    /// GPUI only places it. The snapshot changes only with the size.
    #[cfg(target_os = "macos")]
    Layer,
}

#[derive(Clone)]
pub struct Frame {
    pub pixels: Pixels,
    pub width: u32,
    pub height: u32,
}

impl Frame {
    /// The CPU image, which the window's atlas must be told to drop.
    pub fn image(&self) -> Option<&Arc<RenderImage>> {
        match &self.pixels {
            Pixels::Image(image) => Some(image),
            #[cfg(target_os = "macos")]
            Pixels::Surface(_) | Pixels::Layer => None,
        }
    }
}

/// What the viewer shows; replaced as a whole on every change.
#[derive(Clone)]
pub struct Snapshot {
    pub status: StreamStatus,
    pub frame: Option<Frame>,
    pub input: bool,
    pub screen: Option<Screen>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Snapshot {
            status: StreamStatus::Connecting(None),
            frame: None,
            input: false,
            screen: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchPhase {
    Begin,
    Move,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Home,
    Back,
    Recents,
    Power,
}

/// A key press, already mapped for the platform by the viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// iOS: a HID usage, with Shift held around it.
    Hid { usage: u8, shift: bool },
    /// Android: an `android.view.KeyEvent` code.
    AndroidCode(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// Normalized 0..1 in the displayed frame.
    Touch {
        phase: TouchPhase,
        x: f32,
        y: f32,
    },
    Key(Key),
    /// iOS only: a trackpad or wheel scroll at `x, y`, moving the content by
    /// `dx, dy` (fractions of the frame, DOM wheel signs: positive `dy`
    /// scrolls down). Android scrolls with touch drags instead.
    Scroll {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    /// Android only (iOS input is HID usages).
    Text(String),
    Button(Button),
    /// iOS only.
    Rotate,
}

/// A running stream; dropping it stops everything.
pub struct StreamHandle {
    input: mpsc::UnboundedSender<Input>,
    cancel: CancellationToken,
}

impl StreamHandle {
    pub fn send(&self, input: Input) {
        let _ = self.input.send(input);
    }

    /// A handle that goes nowhere (fixtures).
    pub fn detached() -> Self {
        StreamHandle {
            input: mpsc::unbounded_channel().0,
            cancel: CancellationToken::new(),
        }
    }
}

impl Drop for StreamHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Where decoded pictures go when the viewer shows them natively.
#[cfg(target_os = "macos")]
pub type ScreenSink = Arc<super::screen_layer::LayerSink>;
#[cfg(not(target_os = "macos"))]
pub type ScreenSink = std::convert::Infallible;

/// Start streaming one simulator (`name`: `iPhone 16`). `snapshot`
/// receives every change; with a `screen`, iOS pictures go to it instead.
pub fn start(
    runtime: &tokio::runtime::Handle,
    endpoint: HubEndpoint,
    platform: SimulatorPlatform,
    id: String,
    name: &str,
    screen: Option<ScreenSink>,
) -> (StreamHandle, watch::Receiver<Snapshot>) {
    let (snapshot_tx, snapshot_rx) = watch::channel(Snapshot::default());
    let (input_tx, input_rx) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let hub = Hub {
        endpoint,
        id,
        snapshot: snapshot_tx,
        upside_down: !name.starts_with("iPhone"),
        screen,
    };
    let token = cancel.clone();
    runtime.spawn(async move {
        let run = async {
            match platform {
                SimulatorPlatform::Ios => run_ios(hub, input_rx).await,
                SimulatorPlatform::Android => run_android(hub, input_rx).await,
            }
        };
        tokio::select! {
            _ = run => {}
            _ = token.cancelled() => {}
        }
    });
    (
        StreamHandle {
            input: input_tx,
            cancel,
        },
        snapshot_rx,
    )
}

struct Hub {
    endpoint: HubEndpoint,
    id: String,
    snapshot: watch::Sender<Snapshot>,
    /// Whether the device turns upside down (iPads do, iPhones don't).
    upside_down: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    screen: Option<ScreenSink>,
}

impl Hub {
    fn http_url(&self, platform: SimulatorPlatform, path: &str) -> String {
        format!("{}{}{path}", self.endpoint.origin, platform.vendor())
    }

    fn ws_request(
        &self,
        platform: SimulatorPlatform,
        path: &str,
    ) -> Result<tungstenite::handshake::client::Request, String> {
        let origin = self
            .endpoint
            .origin
            .replacen("http://", "ws://", 1)
            .replacen("https://", "wss://", 1);
        let mut request = format!("{origin}{}{path}", platform.vendor())
            .into_client_request()
            .map_err(|e| e.to_string())?;
        let bearer = format!("Bearer {}", self.endpoint.token)
            .parse()
            .map_err(|_| "invalid hub token".to_string())?;
        request.headers_mut().insert("Authorization", bearer);
        Ok(request)
    }

    fn connecting(&self, detail: Option<String>) {
        self.snapshot.send_modify(|s| {
            if s.frame.is_none() || detail.is_some() {
                s.status = StreamStatus::Connecting(detail);
            }
        });
    }

    fn frame(&self, frame: Frame) {
        self.snapshot.send_modify(|s| {
            s.status = StreamStatus::Streaming;
            s.frame = Some(frame);
        });
    }

    fn input(&self, connected: bool) {
        self.snapshot.send_if_modified(|s| {
            let changed = s.input != connected;
            s.input = connected;
            changed
        });
    }
}

/// RGBA pixels → a paintable BGRA image.
fn bgra_frame(mut rgba: image::RgbaImage) -> Frame {
    let (width, height) = rgba.dimensions();
    halterio_visual::image::rgba_to_bgra(&mut rgba);
    Frame {
        pixels: Pixels::Image(Arc::new(RenderImage::new([image::Frame::new(rgba)]))),
        width,
        height,
    }
}

fn decode_jpeg(bytes: &[u8], rotation: Rotation) -> Option<Frame> {
    let decoded = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?;
    let rgba = decoded.into_rgba8();
    Some(bgra_frame(match rotation {
        Rotation::None => rgba,
        Rotation::Clockwise => image::imageops::rotate90(&rgba),
        Rotation::CounterClockwise => image::imageops::rotate270(&rgba),
        Rotation::Half => image::imageops::rotate180(&rgba),
    }))
}

// ---------------------------------------------------------------------------
// iOS
// ---------------------------------------------------------------------------

/// Splits a `multipart/x-mixed-replace` MJPEG body into JPEG parts. serve-sim
/// sends a `Content-Length` with every part; without one a part ends at the
/// JPEG end-of-image marker.
#[derive(Default)]
pub struct MjpegParser {
    buffer: Vec<u8>,
}

impl MjpegParser {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.buffer.extend_from_slice(bytes);
        let mut parts = Vec::new();
        loop {
            let Some(start) = find(&self.buffer, b"\xff\xd8") else {
                // Keep a trailing 0xff: the marker may straddle two reads.
                let keep = usize::from(self.buffer.last() == Some(&0xff));
                self.buffer.drain(..self.buffer.len() - keep);
                break;
            };
            let length = content_length(&self.buffer[..start]);
            let end = match length {
                Some(length) if self.buffer.len() >= start + length => Some(start + length),
                Some(_) => None,
                None => find(&self.buffer[start + 2..], b"\xff\xd9").map(|i| start + 2 + i + 2),
            };
            let Some(end) = end else {
                self.buffer.drain(..start.saturating_sub(256).min(start));
                break;
            };
            parts.push(self.buffer[start..end].to_vec());
            self.buffer.drain(..end);
        }
        // A part that never ends must not grow without bound.
        if self.buffer.len() > 32 * 1024 * 1024 {
            self.buffer.clear();
        }
        parts
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The `Content-Length` in the part headers right before a JPEG.
fn content_length(headers: &[u8]) -> Option<usize> {
    let text = String::from_utf8_lossy(&headers[headers.len().saturating_sub(512)..]);
    let header = text.rsplit("--").next()?;
    header.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse().ok())?
    })
}

fn tagged(tag: u8, payload: serde_json::Value) -> Message {
    let mut bytes = vec![tag];
    bytes.extend(serde_json::to_vec(&payload).unwrap_or_default());
    Message::Binary(bytes)
}

/// serve-sim's touch space is the raw portrait framebuffer; a rotated
/// screen maps back into it.
fn ios_raw_point(screen: Option<Screen>, x: f32, y: f32) -> (f32, f32) {
    match screen {
        Some(screen) if screen.width <= screen.height => match screen.orientation {
            Orientation::LandscapeLeft => (y, 1.0 - x),
            Orientation::LandscapeRight => (1.0 - y, x),
            Orientation::PortraitUpsideDown => (1.0 - x, 1.0 - y),
            Orientation::Portrait => (x, y),
        },
        _ => (x, y),
    }
}

fn ios_message(input: &Input, screen: Option<Screen>, upside_down: bool) -> Vec<Message> {
    match input {
        Input::Touch { phase, x, y } => {
            let (x, y) = ios_raw_point(screen, *x, *y);
            let phase = match phase {
                TouchPhase::Begin => "begin",
                TouchPhase::Move => "move",
                TouchPhase::End => "end",
            };
            vec![tagged(
                IOS_TOUCH,
                serde_json::json!({ "type": phase, "x": x, "y": y }),
            )]
        }
        Input::Key(Key::Hid { usage, shift }) => {
            const SHIFT: u8 = 0xe1;
            let key = |phase: &str, usage: u8| {
                tagged(
                    IOS_KEY,
                    serde_json::json!({ "type": phase, "usage": usage }),
                )
            };
            let mut out = Vec::new();
            if *shift {
                out.push(key("down", SHIFT));
            }
            out.push(key("down", *usage));
            out.push(key("up", *usage));
            if *shift {
                out.push(key("up", SHIFT));
            }
            out
        }
        Input::Button(button) => {
            let name = match button {
                Button::Home => "home",
                Button::Recents => "app_switcher",
                Button::Power => "lock",
                Button::Back => return Vec::new(),
            };
            vec![tagged(IOS_BUTTON, serde_json::json!({ "button": name }))]
        }
        Input::Rotate => {
            let next = screen
                .map(|s| s.orientation)
                .unwrap_or(Orientation::Portrait)
                .next(upside_down);
            vec![tagged(
                IOS_ORIENTATION,
                serde_json::json!({ "orientation": next.wire() }),
            )]
        }
        Input::Scroll { x, y, dx, dy } => {
            let (x, y) = ios_raw_point(screen, *x, *y);
            // The same turn as points, applied to the vector.
            let (ox, oy) = ios_raw_point(screen, 0.0, 0.0);
            let (ex, ey) = ios_raw_point(screen, *dx, *dy);
            vec![tagged(
                IOS_SCROLL,
                serde_json::json!({ "dx": ex - ox, "dy": ey - oy, "x": x, "y": y }),
            )]
        }
        Input::Key(Key::AndroidCode(_)) | Input::Text(_) => Vec::new(),
    }
}

/// One display frame: the most often touch moves and scrolls go out.
const INPUT_FRAME: Duration = Duration::from_millis(16);

/// Paces touch moves and scrolls to one per display frame, the first at
/// once and then the newest position (scrolls summed), as browsers coalesce
/// pointer events and the hub's own client paces wheel input. The hub runs
/// input one operation at a time, so a 120 Hz trackpad would otherwise
/// queue up behind the finger. Anything else flushes what is pending first.
#[derive(Default)]
pub struct Pacer {
    pending: Option<Input>,
    next: Option<tokio::time::Instant>,
}

impl Pacer {
    /// What to send now for `input`, in order.
    pub fn push(&mut self, input: Input, now: tokio::time::Instant) -> Vec<Input> {
        let mut out = Vec::new();
        if !paced(&input) {
            out.extend(self.pending.take());
            out.push(input);
            // A new gesture's first move goes out at once.
            self.next = None;
            return out;
        }
        let input = match self.pending.take() {
            Some(Input::Scroll { dx: px, dy: py, .. }) if matches!(input, Input::Scroll { .. }) => {
                match input {
                    Input::Scroll { x, y, dx, dy } => Input::Scroll {
                        x,
                        y,
                        dx: px + dx,
                        dy: py + dy,
                    },
                    other => other,
                }
            }
            Some(Input::Touch { .. }) if matches!(input, Input::Touch { .. }) => input,
            Some(other) => {
                out.push(other);
                input
            }
            None => input,
        };
        if self.next.is_none_or(|at| now >= at) {
            self.next = Some(now + INPUT_FRAME);
            out.push(input);
        } else {
            self.pending = Some(input);
        }
        out
    }

    /// When the pending input is due.
    pub fn deadline(&self) -> Option<tokio::time::Instant> {
        self.pending.as_ref().and(self.next)
    }

    pub fn flush(&mut self, now: tokio::time::Instant) -> Option<Input> {
        let pending = self.pending.take()?;
        self.next = Some(now + INPUT_FRAME);
        Some(pending)
    }
}

fn paced(input: &Input) -> bool {
    matches!(
        input,
        Input::Touch {
            phase: TouchPhase::Move,
            ..
        } | Input::Scroll { .. }
    )
}

/// Sleeps until `deadline`, or forever without one.
async fn until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

async fn run_ios(hub: Hub, mut input: mpsc::UnboundedReceiver<Input>) {
    let hub = Arc::new(hub);
    let (video_up_tx, video_up_rx) = watch::channel(false);
    let video = {
        let hub = hub.clone();
        async move {
            // H.264 in hardware first; MJPEG once the hub or this Mac can't.
            #[cfg(target_os = "macos")]
            loop {
                match ios_avcc(&hub, &video_up_tx).await {
                    AvccEnd::Unsupported(detail) => {
                        tracing::info!(target: "halterio_ui::simulators", "H.264 stream unavailable, using MJPEG: {detail}");
                        break;
                    }
                    AvccEnd::Failed(detail) => {
                        tracing::info!(target: "halterio_ui::simulators", "H.264 stream reconnecting: {detail}");
                        hub.connecting(Some(detail));
                    }
                }
                tokio::time::sleep(RETRY_DELAY).await;
            }
            loop {
                if let Err(detail) = ios_video(&hub, &video_up_tx).await {
                    hub.connecting(Some(detail));
                }
                tokio::time::sleep(RETRY_DELAY).await;
            }
        }
    };
    let control = async move {
        let mut video_up = video_up_rx;
        loop {
            // The helper admits input only once its capture runs, which the
            // MJPEG request starts.
            while !*video_up.borrow_and_update() {
                if video_up.changed().await.is_err() {
                    return;
                }
            }
            if let Err(e) = ios_input(&hub, &mut input).await {
                tracing::debug!(target: "halterio_ui::simulators", "iOS input: {e}");
            }
            hub.input(false);
            tokio::time::sleep(RETRY_DELAY).await;
        }
    };
    tokio::join!(video, control);
}

/// One packet of serve-sim's `stream.avcc`: a big-endian `u32` length, then
/// a tag byte and the payload.
#[derive(Debug, PartialEq, Eq)]
pub enum AvccPacket {
    /// An `AVCDecoderConfigurationRecord` (SPS and PPS).
    Description(Vec<u8>),
    Keyframe(Vec<u8>),
    Delta(Vec<u8>),
    /// A JPEG of the screen, shown until the first decoded picture.
    Seed(Vec<u8>),
}

/// Splits a `stream.avcc` body into packets.
#[derive(Default)]
pub struct AvccParser {
    buffer: Vec<u8>,
}

impl AvccParser {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<AvccPacket>, String> {
        self.buffer.extend_from_slice(bytes);
        let mut packets = Vec::new();
        let mut at = 0;
        while let Some(header) = self.buffer.get(at..at + 4) {
            let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
            if len > 32 * 1024 * 1024 {
                return Err("The simulator stream sent an oversized packet.".into());
            }
            let Some(packet) = self.buffer.get(at + 4..at + 4 + len) else {
                break;
            };
            if let Some((&tag, payload)) = packet.split_first() {
                let payload = payload.to_vec();
                packets.extend(match tag {
                    1 => Some(AvccPacket::Description(payload)),
                    2 => Some(AvccPacket::Keyframe(payload)),
                    3 => Some(AvccPacket::Delta(payload)),
                    4 => Some(AvccPacket::Seed(payload)),
                    _ => None,
                });
            }
            at += 4 + len;
        }
        self.buffer.drain(..at);
        Ok(packets)
    }
}

#[cfg(target_os = "macos")]
enum AvccEnd {
    /// Retry the H.264 stream.
    Failed(String),
    /// Fall back to MJPEG for good.
    Unsupported(String),
}

/// Decoded pictures fall this many packets behind before reconnecting (a
/// reconnect starts at a keyframe, as t3code's decode-queue limit).
#[cfg(target_os = "macos")]
const AVCC_MAX_BACKLOG: usize = 8;

/// How soon a rotation turns a still picture.
#[cfg(target_os = "macos")]
const REORIENT_POLL: Duration = Duration::from_millis(100);

/// Decodes packets in order on its own thread; publishes only the newest
/// picture when it is behind.
#[cfg(target_os = "macos")]
struct AvccDecoder {
    packets: std::sync::mpsc::Sender<AvccPacket>,
    pending: Arc<std::sync::atomic::AtomicUsize>,
    /// Set when VideoToolbox rejects the stream.
    failed: Arc<std::sync::Mutex<Option<String>>>,
}

#[cfg(target_os = "macos")]
impl AvccDecoder {
    fn spawn(snapshot: watch::Sender<Snapshot>, screen: Option<ScreenSink>) -> Self {
        use super::videotoolbox::{Decoder, Picture, PixelFormat, Rotator, parse_avcc};
        // The native layer shows BGRA; GPUI's surface pass reads NV12.
        let format = if screen.is_some() {
            PixelFormat::Bgra
        } else {
            PixelFormat::Nv12
        };
        use std::sync::atomic::Ordering;
        let (packets, rx) = std::sync::mpsc::channel::<AvccPacket>();
        let pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let failed = Arc::new(std::sync::Mutex::new(None));
        let (backlog, failure) = (pending.clone(), failed.clone());
        let fail = move |detail: String| {
            if let Ok(mut slot) = failure.lock() {
                slot.get_or_insert(detail);
            }
        };
        let spawned = std::thread::Builder::new()
            .name("simulator-videotoolbox".into())
            .spawn(move || {
                let mut decoder: Option<Decoder> = None;
                let mut rotator = Rotator::new();
                let mut want_keyframe = true;
                let mut decoded = false;
                // The newest upright picture and the turn it is shown with.
                let mut last: Option<Picture> = None;
                let mut shown = Rotation::None;
                let mut present = |picture: &Picture, rotation: Rotation| {
                    let picture = match rotator.as_mut() {
                        Some(rotator) => match rotator.rotate(picture, rotation) {
                            Ok(rotated) => rotated,
                            Err(e) => {
                                tracing::warn!(target: "halterio_ui::simulators", "{e}");
                                picture.clone()
                            }
                        },
                        None => picture.clone(),
                    };
                    let (width, height) = (picture.width(), picture.height());
                    let Some(screen) = screen.as_ref() else {
                        publish(
                            &snapshot,
                            Frame {
                                pixels: Pixels::Surface(picture),
                                width,
                                height,
                            },
                        );
                        return;
                    };
                    screen.show(&picture);
                    // The viewer re-renders only when the size changes.
                    let placed = {
                        let s = snapshot.borrow();
                        s.status == StreamStatus::Streaming
                            && s.frame.as_ref().is_some_and(|f| {
                                matches!(f.pixels, Pixels::Layer)
                                    && (f.width, f.height) == (width, height)
                            })
                    };
                    if !placed {
                        publish(
                            &snapshot,
                            Frame {
                                pixels: Pixels::Layer,
                                width,
                                height,
                            },
                        );
                    }
                };
                loop {
                    let packet = match rx.recv_timeout(REORIENT_POLL) {
                        Ok(packet) => packet,
                        // A still screen sends nothing after a rotation:
                        // turn the picture already shown.
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            let rotation = ios_rotation(snapshot.borrow().screen);
                            if rotation != shown
                                && let Some(picture) = last.as_ref()
                            {
                                present(picture, rotation);
                                shown = rotation;
                            }
                            continue;
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let behind = backlog.fetch_sub(1, Ordering::Relaxed) > 1;
                    let (key, sample) = match packet {
                        AvccPacket::Description(record) => {
                            decoder = None;
                            want_keyframe = true;
                            match parse_avcc(&record)
                                .ok_or_else(|| "an unreadable avcC record".to_string())
                                .and_then(|avcc| Decoder::new(&avcc, format))
                            {
                                Ok(fresh) => decoder = Some(fresh),
                                Err(e) => fail(e),
                            }
                            continue;
                        }
                        AvccPacket::Seed(jpeg) => {
                            let rotation = ios_rotation(snapshot.borrow().screen);
                            if !decoded && let Some(frame) = decode_jpeg(&jpeg, rotation) {
                                publish(&snapshot, frame);
                            }
                            continue;
                        }
                        AvccPacket::Keyframe(sample) => (true, sample),
                        AvccPacket::Delta(sample) => (false, sample),
                    };
                    let Some(session) = decoder.as_mut() else {
                        continue;
                    };
                    if want_keyframe && !key {
                        continue;
                    }
                    want_keyframe = false;
                    match session.decode(&sample) {
                        Ok(Some(picture)) => {
                            if !decoded {
                                tracing::info!(
                                    target: "halterio_ui::simulators",
                                    "iOS video: H.264 decoded by VideoToolbox, {}x{}",
                                    picture.width(),
                                    picture.height()
                                );
                            }
                            decoded = true;
                            if !behind {
                                shown = ios_rotation(snapshot.borrow().screen);
                                present(&picture, shown);
                            }
                            last = Some(picture);
                        }
                        Ok(None) => {}
                        Err(e) => fail(e),
                    }
                }
            });
        if let Err(e) = spawned
            && let Ok(mut slot) = failed.lock()
        {
            *slot = Some(format!("the decoder thread: {e}"));
        }
        AvccDecoder {
            packets,
            pending,
            failed,
        }
    }

    fn send(&self, packet: AvccPacket) -> bool {
        self.pending
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.packets.send(packet).is_ok()
    }

    fn backlog(&self) -> usize {
        self.pending.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn failure(&self) -> Option<String> {
        self.failed.lock().ok().and_then(|slot| slot.clone())
    }
}

#[cfg(target_os = "macos")]
fn publish(snapshot: &watch::Sender<Snapshot>, frame: Frame) {
    snapshot.send_modify(|s| {
        s.status = StreamStatus::Streaming;
        s.frame = Some(frame);
    });
}

/// serve-sim's H.264 stream, decoded by VideoToolbox. Packets are read as
/// they come, so none queue in the socket behind a slow paint.
#[cfg(target_os = "macos")]
async fn ios_avcc(hub: &Hub, up: &watch::Sender<bool>) -> AvccEnd {
    let url = hub.http_url(
        SimulatorPlatform::Ios,
        &format!("/helper/{}/stream.avcc", url_encode(&hub.id)),
    );
    let response = match reqwest::Client::new()
        .get(url)
        .bearer_auth(&hub.endpoint.token)
        // A live stream: never wait on a compressor's buffer.
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .await
    {
        Ok(response) => response,
        Err(e) => return AvccEnd::Failed(crate::user_error::logged("Couldn’t reach the device hub.", &e)),
    };
    let status = response.status();
    // 404/405: an older hub; 409: the hub streams over WebRTC only.
    if matches!(status.as_u16(), 404 | 405 | 409 | 410) {
        return AvccEnd::Unsupported(format!("stream.avcc answered {status}"));
    }
    if !status.is_success() {
        return AvccEnd::Failed(format!("The simulator stream answered {status}."));
    }
    let _ = up.send(true);
    let decoder = AvccDecoder::spawn(hub.snapshot.clone(), hub.screen.clone());
    let mut parser = AvccParser::default();
    let mut body = response.bytes_stream();
    loop {
        let chunk = match tokio::time::timeout(FIRST_FRAME_TIMEOUT, body.next()).await {
            // An idle simulator sends nothing; that is not a failure.
            Err(_) => continue,
            Ok(None) => return AvccEnd::Failed("The simulator stream ended. Reconnecting…".into()),
            Ok(Some(Err(e))) => {
                return AvccEnd::Failed(crate::user_error::logged("The simulator stream stopped.", &e));
            }
            Ok(Some(Ok(chunk))) => chunk,
        };
        let packets = match parser.push(&chunk) {
            Ok(packets) => packets,
            Err(detail) => return AvccEnd::Failed(detail),
        };
        for packet in packets {
            if !decoder.send(packet) {
                return AvccEnd::Unsupported("the decoder thread stopped".into());
            }
        }
        if let Some(detail) = decoder.failure() {
            return AvccEnd::Unsupported(detail);
        }
        if decoder.backlog() > AVCC_MAX_BACKLOG {
            return AvccEnd::Failed("Video decoder fell behind. Reconnecting…".into());
        }
    }
}

async fn ios_video(hub: &Hub, up: &watch::Sender<bool>) -> Result<(), String> {
    let url = hub.http_url(
        SimulatorPlatform::Ios,
        &format!("/helper/{}/stream.mjpeg", url_encode(&hub.id)),
    );
    let response = reqwest::Client::new()
        .get(url)
        .bearer_auth(&hub.endpoint.token)
        // A live stream: never wait on a compressor's buffer.
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(|e| crate::user_error::logged("Couldn’t reach the device hub.", &e))?;
    if !response.status().is_success() {
        return Err(format!(
            "The simulator stream answered {}.",
            response.status()
        ));
    }
    let _ = up.send(true);
    // The hub sends up to 60 full-size JPEGs a second, faster than one
    // decodes. Reading never waits on decoding, and decoding takes only the
    // newest part: a reader that paused would let parts queue in the socket
    // and every shown frame would be that much behind the input.
    let (newest_tx, mut newest_rx) = watch::channel::<Option<Arc<Vec<u8>>>>(None);
    let decode = async {
        while newest_rx.changed().await.is_ok() {
            let Some(jpeg) = newest_rx.borrow_and_update().clone() else {
                continue;
            };
            let rotation = ios_rotation(hub.snapshot.borrow().screen);
            let frame = tokio::task::spawn_blocking(move || decode_jpeg(&jpeg, rotation))
                .await
                .ok()
                .flatten();
            if let Some(frame) = frame {
                hub.frame(frame);
            }
        }
    };
    let read = async {
        let mut parser = MjpegParser::default();
        let mut body = response.bytes_stream();
        loop {
            let chunk = tokio::time::timeout(FIRST_FRAME_TIMEOUT, body.next()).await;
            let chunk = match chunk {
                // An idle simulator sends nothing; that is not a failure.
                Err(_) => continue,
                Ok(None) => return Err("The simulator stream ended. Reconnecting…".into()),
                Ok(Some(Err(e))) => return Err(crate::user_error::logged("The simulator stream stopped.", &e)),
                Ok(Some(Ok(chunk))) => chunk,
            };
            if let Some(jpeg) = parser.push(&chunk).pop() {
                newest_tx.send_replace(Some(Arc::new(jpeg)));
            }
        }
    };
    tokio::select! {
        result = read => result,
        () = decode => Err("The simulator stream ended. Reconnecting…".into()),
    }
}

async fn ios_input(hub: &Hub, input: &mut mpsc::UnboundedReceiver<Input>) -> Result<(), String> {
    let request = hub.ws_request(
        SimulatorPlatform::Ios,
        &format!("/helper/ws?device={}", url_encode(&hub.id)),
    )?;
    let (socket, _) = tokio_tungstenite::connect_async(request)
        .await
        .map_err(|e| e.to_string())?;
    let (mut sink, mut stream) = socket.split();
    let mut admitted = false;
    let mut unavailable = false;
    let mut pacer = Pacer::default();
    loop {
        tokio::select! {
            message = stream.next() => {
                let bytes = match message {
                    Some(Ok(Message::Binary(bytes))) => bytes,
                    Some(Ok(Message::Close(_))) | None => return Err("input socket closed".into()),
                    Some(Err(e)) => return Err(e.to_string()),
                    Some(Ok(_)) => continue,
                };
                match bytes.first() {
                    Some(&IOS_INPUT_ADMITTED) => {
                        admitted = true;
                        hub.input(!unavailable);
                    }
                    Some(&IOS_SCREEN_CONFIG) => {
                        let Ok(config) = serde_json::from_slice::<serde_json::Value>(&bytes[1..]) else {
                            continue;
                        };
                        unavailable = config["inputUnavailable"].as_bool() == Some(true);
                        hub.input(admitted && !unavailable);
                        let screen = (|| {
                            Some(Screen {
                                width: config["width"].as_f64()? as f32,
                                height: config["height"].as_f64()? as f32,
                                orientation: Orientation::parse(config["orientation"].as_str()?)?,
                            })
                        })();
                        if screen.is_some() {
                            hub.snapshot.send_modify(|s| s.screen = screen);
                        }
                    }
                    _ => {}
                }
            }
            next = input.recv() => {
                let Some(next) = next else { return Ok(()) };
                if !admitted || unavailable {
                    continue;
                }
                let screen = hub.snapshot.borrow().screen;
                for input in pacer.push(next, tokio::time::Instant::now()) {
                    for message in ios_message(&input, screen, hub.upside_down) {
                        sink.send(message).await.map_err(|e| e.to_string())?;
                    }
                }
            }
            () = until(pacer.deadline()) => {
                let screen = hub.snapshot.borrow().screen;
                if let Some(input) = pacer.flush(tokio::time::Instant::now()) {
                    for message in ios_message(&input, screen, hub.upside_down) {
                        sink.send(message).await.map_err(|e| e.to_string())?;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Android
// ---------------------------------------------------------------------------

/// A SEMU packet's H.264 payload and whether it is a keyframe; packets
/// without the header are a bare access unit.
pub fn parse_semu(bytes: &[u8]) -> (&[u8], Option<bool>) {
    if bytes.len() > SEMU_HEADER
        && u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == SEMU_MAGIC
        && bytes[4] == 1
    {
        return (&bytes[SEMU_HEADER..], Some(bytes[5] & 1 != 0));
    }
    (bytes, None)
}

/// Whether an Annex B access unit holds an IDR slice or an SPS.
pub fn is_keyframe(unit: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < unit.len() {
        if unit[i] == 0 && unit[i + 1] == 0 {
            let code = if unit[i + 2] == 1 {
                3
            } else if unit[i + 2] == 0 && unit[i + 3] == 1 {
                4
            } else {
                i += 1;
                continue;
            };
            if let Some(header) = unit.get(i + code) {
                let kind = header & 0x1f;
                if kind == 5 || kind == 7 {
                    return true;
                }
            }
            i += code + 1;
            continue;
        }
        i += 1;
    }
    false
}

fn android_message(input: &Input) -> Vec<Message> {
    let json = |value: serde_json::Value| Message::Text(value.to_string());
    match input {
        Input::Touch { phase, x, y } => {
            let action = match phase {
                TouchPhase::Begin => "down",
                TouchPhase::Move => "move",
                TouchPhase::End => "up",
            };
            vec![json(serde_json::json!({
                "type": "touch", "action": action, "x": x, "y": y,
            }))]
        }
        Input::Key(Key::AndroidCode(code)) => {
            vec![json(serde_json::json!({ "type": "key", "keycode": code }))]
        }
        Input::Text(text) => text_chunks(text, ANDROID_MAX_TEXT_BYTES)
            .into_iter()
            .map(|chunk| json(serde_json::json!({ "type": "text", "text": chunk })))
            .collect(),
        Input::Button(button) => {
            let kind = match button {
                Button::Home => "home",
                Button::Back => "back",
                Button::Recents => "recents",
                Button::Power => "power",
            };
            vec![json(serde_json::json!({ "type": kind }))]
        }
        Input::Key(Key::Hid { .. }) | Input::Rotate | Input::Scroll { .. } => Vec::new(),
    }
}

/// Split text into chunks of at most `max` UTF-8 bytes on char boundaries.
pub fn text_chunks(text: &str, max: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut chunk = String::new();
    for c in text.chars() {
        if chunk.len() + c.len_utf8() > max {
            chunks.push(std::mem::take(&mut chunk));
        }
        chunk.push(c);
    }
    if !chunk.is_empty() {
        chunks.push(chunk);
    }
    chunks
}

async fn run_android(hub: Hub, mut input: mpsc::UnboundedReceiver<Input>) {
    loop {
        if let Err(detail) = android_session(&hub, &mut input).await {
            hub.connecting(Some(detail));
        }
        hub.input(false);
        tokio::time::sleep(RETRY_DELAY).await;
    }
}

/// Packets go to a decoder thread in order (H.264 needs every one); it
/// converts only the newest decoded picture when it is behind. `None`
/// resets the decoder.
struct DecoderThread {
    packets: std::sync::mpsc::Sender<Option<Vec<u8>>>,
    /// Packets sent and not yet taken by the thread.
    pending: Arc<std::sync::atomic::AtomicUsize>,
}

impl DecoderThread {
    fn spawn(hub: watch::Sender<Snapshot>) -> Self {
        use std::sync::atomic::Ordering;
        let (packets, rx) = std::sync::mpsc::channel::<Option<Vec<u8>>>();
        let pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let backlog = pending.clone();
        let spawned = std::thread::Builder::new()
            .name("simulator-h264".into())
            .spawn(move || {
                let mut decoder = match openh264::decoder::Decoder::new() {
                    Ok(decoder) => decoder,
                    Err(e) => {
                        hub.send_modify(|s| {
                            s.status = StreamStatus::Connecting(Some(crate::user_error::logged(
                                "Couldn’t start the video decoder.",
                                &e,
                            )))
                        });
                        return;
                    }
                };
                while let Ok(packet) = rx.recv() {
                    let behind = backlog.fetch_sub(1, Ordering::Relaxed) > 1;
                    let Some(packet) = packet else {
                        if let Ok(fresh) = openh264::decoder::Decoder::new() {
                            decoder = fresh;
                        }
                        continue;
                    };
                    let Ok(Some(yuv)) = decoder.decode(&packet) else {
                        continue;
                    };
                    if behind {
                        continue;
                    }
                    use openh264::formats::YUVSource as _;
                    let (width, height) = yuv.dimensions();
                    let mut rgba = vec![0u8; width * height * 4];
                    yuv.write_rgba8(&mut rgba);
                    if let Some(image) =
                        image::RgbaImage::from_raw(width as u32, height as u32, rgba)
                    {
                        let frame = bgra_frame(image);
                        hub.send_modify(|s| {
                            s.status = StreamStatus::Streaming;
                            s.frame = Some(frame);
                        });
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(target: "halterio_ui::simulators", "H.264 decoder thread: {e}");
        }
        DecoderThread { packets, pending }
    }

    fn send(&self, packet: Option<Vec<u8>>) -> bool {
        self.pending
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.packets.send(packet).is_ok()
    }
}

async fn android_session(
    hub: &Hub,
    input: &mut mpsc::UnboundedReceiver<Input>,
) -> Result<(), String> {
    let request = hub.ws_request(
        SimulatorPlatform::Android,
        &format!("/ws?device={}&frame-meta=1", url_encode(&hub.id)),
    )?;
    let (socket, _) = tokio_tungstenite::connect_async(request)
        .await
        .map_err(|e| crate::user_error::logged("Couldn’t reach the emulator stream.", &e))?;
    let (mut sink, mut stream) = socket.split();
    hub.input(true);
    let decoder = DecoderThread::spawn(hub.snapshot.clone());
    let mut keyframe_seen = false;
    let mut last_keyframe_request: Option<tokio::time::Instant> = None;
    let reset_video = Message::Text(r#"{"type":"reset-video","ack":false}"#.into());
    let mut pacer = Pacer::default();
    loop {
        tokio::select! {
            message = stream.next() => {
                match message {
                    Some(Ok(Message::Binary(bytes))) => {
                        let (unit, key) = parse_semu(&bytes);
                        let key = key.unwrap_or_else(|| is_keyframe(unit));
                        if !keyframe_seen && !key {
                            let due = last_keyframe_request
                                .is_none_or(|at| at.elapsed() > Duration::from_secs(1));
                            if due {
                                last_keyframe_request = Some(tokio::time::Instant::now());
                                sink.send(reset_video.clone()).await.map_err(|e| e.to_string())?;
                            }
                            continue;
                        }
                        keyframe_seen = true;
                        if !decoder.send(Some(unit.to_vec())) {
                            return Err("The H.264 decoder stopped.".into());
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        // The encoder restarts at a new size when the device
                        // rotates; the next keyframe brings a fresh SPS.
                        let session = serde_json::from_str::<serde_json::Value>(&text)
                            .is_ok_and(|v| v["type"] == "video-session");
                        if session {
                            decoder.send(None);
                            keyframe_seen = false;
                            sink.send(reset_video.clone()).await.map_err(|e| e.to_string())?;
                        }
                    }
                    Some(Ok(Message::Close(frame))) => {
                        return Err(frame
                            .map(|f| f.reason.to_string())
                            .filter(|r| !r.is_empty())
                            .unwrap_or_else(|| "The emulator stream closed. Reconnecting…".into()));
                    }
                    None => return Err("The emulator stream closed. Reconnecting…".into()),
                    Some(Err(e)) => return Err(e.to_string()),
                    Some(Ok(_)) => {}
                }
            }
            next = input.recv() => {
                let Some(next) = next else { return Ok(()) };
                for input in pacer.push(next, tokio::time::Instant::now()) {
                    for message in android_message(&input) {
                        sink.send(message).await.map_err(|e| e.to_string())?;
                    }
                }
            }
            () = until(pacer.deadline()) => {
                if let Some(input) = pacer.flush(tokio::time::Instant::now()) {
                    for message in android_message(&input) {
                        sink.send(message).await.map_err(|e| e.to_string())?;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([200, 30, 60]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut out, image::ImageFormat::Jpeg)
            .unwrap();
        out.into_inner()
    }

    fn part(jpeg: &[u8], with_length: bool) -> Vec<u8> {
        let mut out = b"--frame\r\nContent-Type: image/jpeg\r\n".to_vec();
        if with_length {
            out.extend(format!("Content-Length: {}\r\n", jpeg.len()).bytes());
        }
        out.extend(b"\r\n");
        out.extend(jpeg);
        out.extend(b"\r\n");
        out
    }

    #[test]
    fn mjpeg_parts_split_across_reads_come_out_whole() {
        let a = jpeg(8, 16);
        let b = jpeg(4, 4);
        let mut body = part(&a, true);
        body.extend(part(&b, false));
        let mut parser = MjpegParser::default();
        let mut parts = Vec::new();
        for chunk in body.chunks(7) {
            parts.extend(parser.push(chunk));
        }
        assert_eq!(parts, vec![a.clone(), b]);
        let frame = decode_jpeg(&a, Rotation::None).unwrap();
        assert_eq!((frame.width, frame.height), (8, 16));
    }

    #[test]
    fn semu_headers_carry_the_keyframe_flag() {
        let mut packet = SEMU_MAGIC.to_be_bytes().to_vec();
        packet.extend([1, 1, 0, 0]);
        packet.extend(7u64.to_be_bytes());
        packet.extend([0, 0, 0, 1, 0x65, 0xaa]);
        let (unit, key) = parse_semu(&packet);
        assert_eq!(key, Some(true));
        assert_eq!(unit, &[0, 0, 0, 1, 0x65, 0xaa]);

        let bare = [0, 0, 1, 0x41, 0x9a];
        assert_eq!(parse_semu(&bare), (&bare[..], None));
        assert!(!is_keyframe(&bare));
        assert!(is_keyframe(&[0, 0, 0, 1, 0x67, 0x42, 0, 0, 1, 0x68]));
    }

    #[test]
    fn moves_and_scrolls_go_out_once_a_frame_newest_first_and_summed() {
        let at = tokio::time::Instant::now();
        let ms = |n| at + Duration::from_millis(n);
        let touch = |phase, x| Input::Touch { phase, x, y: 0.5 };
        let mut pacer = Pacer::default();
        assert_eq!(
            pacer.push(touch(TouchPhase::Begin, 0.1), at),
            [touch(TouchPhase::Begin, 0.1)]
        );
        // The first move goes out at once; the next two wait, the newest wins.
        assert_eq!(
            pacer.push(touch(TouchPhase::Move, 0.2), ms(1)),
            [touch(TouchPhase::Move, 0.2)]
        );
        assert!(pacer.push(touch(TouchPhase::Move, 0.3), ms(5)).is_empty());
        assert!(pacer.push(touch(TouchPhase::Move, 0.4), ms(9)).is_empty());
        assert_eq!(pacer.deadline(), Some(ms(17)));
        assert_eq!(pacer.flush(ms(17)), Some(touch(TouchPhase::Move, 0.4)));
        assert_eq!(pacer.deadline(), None);
        // An end flushes the pending move before it.
        assert!(pacer.push(touch(TouchPhase::Move, 0.5), ms(20)).is_empty());
        assert_eq!(
            pacer.push(touch(TouchPhase::End, 0.5), ms(21)),
            [touch(TouchPhase::Move, 0.5), touch(TouchPhase::End, 0.5)]
        );

        let scroll = |x, dy| Input::Scroll {
            x,
            y: 0.5,
            dx: 0.0,
            dy,
        };
        assert_eq!(pacer.push(scroll(0.1, 0.01), ms(40)), [scroll(0.1, 0.01)]);
        assert!(pacer.push(scroll(0.2, 0.02), ms(45)).is_empty());
        assert!(pacer.push(scroll(0.3, 0.03), ms(50)).is_empty());
        let Some(Input::Scroll { x, dy, .. }) = pacer.flush(ms(56)) else {
            panic!("a summed scroll");
        };
        assert_eq!(x, 0.3);
        assert!((dy - 0.05).abs() < 1e-6);
    }

    #[test]
    fn ios_scrolls_turn_with_the_screen() {
        let landscape = Some(Screen {
            width: 390.0,
            height: 844.0,
            orientation: Orientation::LandscapeLeft,
        });
        let messages = ios_message(
            &Input::Scroll {
                x: 0.25,
                y: 0.5,
                dx: 0.0,
                dy: 0.1,
            },
            landscape,
            false,
        );
        let Message::Binary(bytes) = &messages[0] else {
            panic!("a binary message");
        };
        assert_eq!(bytes[0], IOS_SCROLL);
        let body: serde_json::Value = serde_json::from_slice(&bytes[1..]).unwrap();
        // Scrolling down the turned screen scrolls along the portrait x axis.
        assert!((body["dx"].as_f64().unwrap() - 0.1).abs() < 1e-6);
        assert!(body["dy"].as_f64().unwrap().abs() < 1e-6);
        assert_eq!(
            (body["x"].as_f64().unwrap(), body["y"].as_f64().unwrap()),
            (0.5, 0.75)
        );
    }

    #[test]
    fn iphones_rotate_past_upside_down() {
        let cycle = |upside_down| {
            let mut at = Orientation::Portrait;
            (0..4)
                .map(|_| {
                    at = at.next(upside_down);
                    at
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            cycle(false),
            [
                Orientation::LandscapeLeft,
                Orientation::LandscapeRight,
                Orientation::Portrait,
                Orientation::LandscapeLeft
            ]
        );
        assert_eq!(
            cycle(true),
            [
                Orientation::LandscapeLeft,
                Orientation::PortraitUpsideDown,
                Orientation::LandscapeRight,
                Orientation::Portrait
            ]
        );
    }

    #[test]
    fn rotated_ios_screens_turn_the_portrait_framebuffer_upright() {
        let screen = |width, height, orientation| {
            Some(Screen {
                width,
                height,
                orientation,
            })
        };
        assert_eq!(
            ios_rotation(screen(390.0, 844.0, Orientation::LandscapeLeft)),
            Rotation::Clockwise
        );
        assert_eq!(
            ios_rotation(screen(390.0, 844.0, Orientation::LandscapeRight)),
            Rotation::CounterClockwise
        );
        assert_eq!(
            ios_rotation(screen(390.0, 844.0, Orientation::PortraitUpsideDown)),
            Rotation::Half
        );
        assert_eq!(
            ios_rotation(screen(390.0, 844.0, Orientation::Portrait)),
            Rotation::None
        );
        // A framebuffer that is already landscape is shown as it comes.
        assert_eq!(
            ios_rotation(screen(844.0, 390.0, Orientation::LandscapeLeft)),
            Rotation::None
        );
        assert_eq!(ios_rotation(None), Rotation::None);
    }

    #[test]
    fn avcc_bodies_split_into_tagged_packets_across_reads() {
        let packet = |tag: u8, payload: &[u8]| {
            let mut bytes = ((payload.len() + 1) as u32).to_be_bytes().to_vec();
            bytes.push(tag);
            bytes.extend_from_slice(payload);
            bytes
        };
        let body = [
            packet(4, b"jpeg"),
            packet(1, &[1, 2]),
            packet(2, &[0, 0, 0, 1, 0x65]),
            packet(9, b"unknown"),
            packet(3, &[0, 0, 0, 1, 0x41]),
        ]
        .concat();
        let mut parser = AvccParser::default();
        let mut packets = Vec::new();
        for chunk in body.chunks(3) {
            packets.extend(parser.push(chunk).unwrap());
        }
        assert_eq!(
            packets,
            vec![
                AvccPacket::Seed(b"jpeg".to_vec()),
                AvccPacket::Description(vec![1, 2]),
                AvccPacket::Keyframe(vec![0, 0, 0, 1, 0x65]),
                AvccPacket::Delta(vec![0, 0, 0, 1, 0x41]),
            ]
        );
        assert!(AvccParser::default().push(&u32::MAX.to_be_bytes()).is_err());
    }

    #[test]
    fn android_h264_packets_decode_into_frames() {
        let mut encoder = openh264::encoder::Encoder::new().unwrap();
        let yuv = openh264::formats::YUVBuffer::new(64, 128);
        let unit = encoder.encode(&yuv).unwrap().to_vec();
        assert!(is_keyframe(&unit));
        let mut packet = SEMU_MAGIC.to_be_bytes().to_vec();
        packet.extend([1, 1, 0, 0]);
        packet.extend(0u64.to_be_bytes());
        packet.extend(&unit);
        let (payload, key) = parse_semu(&packet);
        assert_eq!(key, Some(true));

        let (tx, mut rx) = watch::channel(Snapshot::default());
        let decoder = DecoderThread::spawn(tx);
        assert!(decoder.send(Some(payload.to_vec())));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(frame) = rx.borrow_and_update().frame.clone() {
                assert_eq!((frame.width, frame.height), (64, 128));
                break;
            }
            assert!(std::time::Instant::now() < deadline, "no decoded frame");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn rotated_ios_touches_map_into_the_portrait_framebuffer() {
        let screen = |orientation| {
            Some(Screen {
                width: 1206.0,
                height: 2622.0,
                orientation,
            })
        };
        assert_eq!(
            ios_raw_point(screen(Orientation::Portrait), 0.2, 0.7),
            (0.2, 0.7)
        );
        assert_eq!(
            ios_raw_point(screen(Orientation::LandscapeLeft), 0.25, 0.5),
            (0.5, 0.75)
        );
        assert_eq!(
            ios_raw_point(screen(Orientation::PortraitUpsideDown), 0.25, 0.5),
            (0.75, 0.5)
        );
        assert_eq!(ios_raw_point(None, 0.1, 0.2), (0.1, 0.2));
    }

    #[test]
    fn ios_key_presses_hold_shift_around_the_key() {
        let messages = ios_message(
            &Input::Key(Key::Hid {
                usage: 0x04,
                shift: true,
            }),
            None,
            false,
        );
        let decoded: Vec<serde_json::Value> = messages
            .iter()
            .map(|m| match m {
                Message::Binary(bytes) => {
                    assert_eq!(bytes[0], IOS_KEY);
                    serde_json::from_slice(&bytes[1..]).unwrap()
                }
                _ => panic!("binary expected"),
            })
            .collect();
        let summary: Vec<(String, u64)> = decoded
            .iter()
            .map(|v| {
                (
                    v["type"].as_str().unwrap().into(),
                    v["usage"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("down".into(), 0xe1),
                ("down".into(), 0x04),
                ("up".into(), 0x04),
                ("up".into(), 0xe1),
            ]
        );
    }

    #[test]
    fn android_text_is_chunked_on_char_boundaries() {
        let text = "é".repeat(200);
        let chunks = text_chunks(&text, ANDROID_MAX_TEXT_BYTES);
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|c| c.len() <= ANDROID_MAX_TEXT_BYTES));
        assert_eq!(chunks.concat(), text);
        let messages = android_message(&Input::Button(Button::Recents));
        assert_eq!(
            messages,
            vec![Message::Text(r#"{"type":"recents"}"#.into())]
        );
    }
}

/// The viewer's client against a real hub: a frame arrives and the helper
/// admits input. Opt in with `HALTERIO_LIVE_SIMULATORS=<simulator name>`;
/// set `HALTERIO_ADAPTERS_DIR` to keep the hub install out of `~/.halterio`.
#[cfg(test)]
mod live {
    use super::*;
    use halterio_engine::simulators::{self, SettingsPatch};

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "starts Expo Device Hub and boots a simulator"]
    async fn a_live_simulator_streams_and_admits_input() {
        let Ok(name) = std::env::var("HALTERIO_LIVE_SIMULATORS") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        simulators::init(dir.path());
        let service = simulators::service().unwrap().clone();
        service
            .configure(SettingsPatch {
                enabled: Some(true),
                ..SettingsPatch::default()
            })
            .await
            .unwrap();
        service.refresh().await.unwrap();
        let opened = service
            .open(SimulatorPlatform::Ios, &name, None)
            .await
            .unwrap();
        let endpoint = service.view().endpoint.unwrap();
        let (handle, mut snapshots) = start(
            &tokio::runtime::Handle::current(),
            endpoint,
            SimulatorPlatform::Ios,
            opened.id.clone(),
            &opened.name,
            None,
        );
        let streamed = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                snapshots.changed().await.unwrap();
                let s = snapshots.borrow_and_update().clone();
                if s.frame.is_some() && s.input && s.screen.is_some() {
                    return s;
                }
            }
        })
        .await
        .expect("a frame, admitted input and a screen config");
        let frame = streamed.frame.unwrap();
        assert!(frame.width > 100 && frame.height > frame.width);
        handle.send(Input::Button(Button::Home));
        handle.send(Input::Touch {
            phase: TouchPhase::Begin,
            x: 0.5,
            y: 0.5,
        });
        handle.send(Input::Touch {
            phase: TouchPhase::End,
            x: 0.5,
            y: 0.5,
        });
        tokio::time::sleep(Duration::from_millis(500)).await;
        drop(handle);
        service
            .shutdown(SimulatorPlatform::Ios, &opened.id)
            .await
            .unwrap();
        service
            .configure(SettingsPatch {
                enabled: Some(false),
                ..SettingsPatch::default()
            })
            .await
            .unwrap();
    }
}
