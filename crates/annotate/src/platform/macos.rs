//! macOS: polled input and ScreenCaptureKit screenshots.
//!
//! Nothing here needs Accessibility or Input Monitoring: the pointer comes
//! from a null `CGEvent`, buttons and modifiers from the combined session
//! state. Screenshots use `SCScreenshotManager` (macOS 14+), loaded at run
//! time like Computer Use's (`crates/engine/src/computer_use/macos.rs`), with
//! a content filter that leaves out Annotate's ink overlay and capsule.
use std::ffi::{CStr, c_void};
use std::sync::OnceLock;
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, ensure};
use block2::RcBlock;
use core_graphics::access::ScreenCaptureAccess;
use core_graphics::base::{kCGBitmapByteOrder32Big, kCGImageAlphaPremultipliedLast};
use core_graphics::color_space::CGColorSpace;
use core_graphics::context::CGContext;
use core_graphics::display::CGDisplay;
use core_graphics::geometry::{CGPoint, CGRect, CGSize};
use core_graphics::image::CGImage;
use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_foundation::{NSArray, NSError};

use super::{Image, Input, Unavailable};
use crate::{Display, Pt};

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(4);
/// `SCStreamErrorUserDeclined`.
const SC_USER_DECLINED: isize = -3801;
const COMBINED_SESSION_STATE: i32 = 0;
const MOUSE_BUTTON_LEFT: u32 = 0;
const FLAG_SHIFT: u64 = 0x0002_0000;
const FLAG_CONTROL: u64 = 0x0004_0000;
const FLAG_ALTERNATE: u64 = 0x0008_0000;
const FLAG_COMMAND: u64 = 0x0010_0000;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventCreate(source: *const c_void) -> *mut c_void;
    fn CGEventGetLocation(event: *mut c_void) -> CGPoint;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: *const c_void);
}

pub fn availability() -> Result<(), Unavailable> {
    if !screen_capture_kit() {
        return Err(Unavailable::OsVersion);
    }
    if !ScreenCaptureAccess.preflight() {
        return Err(Unavailable::ScreenRecording);
    }
    Ok(())
}

/// Shows the system's Screen Recording prompt the first time; after that
/// macOS only lists Halterio in System Settings.
pub fn request_screen_recording() {
    let _ = ScreenCaptureAccess.request();
}

pub fn input() -> Input {
    // SAFETY: plain CoreGraphics queries; the event is released below.
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        let pointer = if event.is_null() {
            Pt::default()
        } else {
            let at = CGEventGetLocation(event);
            CFRelease(event);
            Pt::new(at.x as f32, at.y as f32)
        };
        let flags = CGEventSourceFlagsState(COMBINED_SESSION_STATE);
        Input {
            pointer,
            primary_down: CGEventSourceButtonState(COMBINED_SESSION_STATE, MOUSE_BUTTON_LEFT),
            shift_alone: flags & FLAG_SHIFT != 0
                && flags & (FLAG_CONTROL | FLAG_ALTERNATE | FLAG_COMMAND) == 0,
        }
    }
}

pub fn displays() -> Vec<Display> {
    CGDisplay::active_displays()
        .unwrap_or_default()
        .into_iter()
        .map(|id| {
            let display = CGDisplay::new(id);
            let bounds = display.bounds();
            let pixels = display
                .display_mode()
                .map(|mode| mode.pixel_width() as f64)
                .unwrap_or(bounds.size.width * 2.0);
            Display {
                id,
                origin: Pt::new(bounds.origin.x as f32, bounds.origin.y as f32),
                width: bounds.size.width as f32,
                height: bounds.size.height as f32,
                scale: if bounds.size.width > 0.0 {
                    (pixels / bounds.size.width) as f32
                } else {
                    1.0
                },
            }
        })
        .collect()
}

fn class(name: &CStr) -> Option<&'static AnyClass> {
    AnyClass::get(name)
}

fn screen_capture_kit() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        // SAFETY: loads a system framework; never unloaded.
        let loaded = unsafe {
            !libc::dlopen(
                c"/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit".as_ptr(),
                libc::RTLD_LAZY,
            )
            .is_null()
        };
        // The screenshot manager arrived in macOS 14.
        loaded && class(c"SCScreenshotManager").is_some()
    })
}

/// Moves Objective-C results from ScreenCaptureKit's queue to the caller.
struct Sendable<T>(T);
// SAFETY: each value is handed over once and only used by the receiver.
unsafe impl<T> Send for Sendable<T> {}

fn failure(error: &NSError, doing: &str) -> anyhow::Error {
    if error.code() == SC_USER_DECLINED {
        return Unavailable::ScreenRecording.into();
    }
    anyhow!("{doing}: {}", error.localizedDescription())
}

/// Screenshots of one display, leaving out the windows it's told to. Lives on
/// one thread: it keeps ScreenCaptureKit objects between captures, since
/// listing the shareable content each time would cost tens of milliseconds.
pub struct ScreenSource {
    display: Display,
    filter: Option<Retained<AnyObject>>,
    /// The exclusions the filter was built for.
    built_for: Vec<u32>,
    /// Some excluded window wasn't listed yet (just opened); rebuild after this.
    retry_after: Option<Instant>,
}

impl ScreenSource {
    pub fn new(display: Display) -> Self {
        Self {
            display,
            filter: None,
            built_for: Vec::new(),
            retry_after: None,
        }
    }

    /// The display as pixels no longer than `long_edge` on their long side.
    pub fn capture(&mut self, exclude: &[u32], long_edge: u32) -> anyhow::Result<Image> {
        ensure!(screen_capture_kit(), Unavailable::OsVersion);
        autoreleasepool(|_| {
            let stale = self.filter.is_none()
                || self.built_for != exclude
                || self.retry_after.is_some_and(|at| Instant::now() >= at);
            if stale {
                let (filter, complete) = self.build_filter(exclude)?;
                self.filter = Some(filter);
                self.built_for = exclude.to_vec();
                self.retry_after = (!complete).then(|| Instant::now() + Duration::from_millis(500));
            }
            let (width, height) = pixel_size(&self.display, long_edge);
            let image = screenshot(self.filter.as_deref().expect("built above"), width, height)?;
            image_rgba(&image)
        })
    }

    /// The filter, and whether every excluded window was found.
    fn build_filter(&self, exclude: &[u32]) -> anyhow::Result<(Retained<AnyObject>, bool)> {
        let content = shareable_content()?;
        // SAFETY: `displays` is an NSArray<SCDisplay>.
        let displays: Retained<NSArray<AnyObject>> = unsafe { msg_send![&*content, displays] };
        let screen = displays
            .iter()
            .find(|candidate| {
                // SAFETY: SCDisplay.displayID is a CGDirectDisplayID.
                let id: u32 = unsafe { msg_send![&**candidate, displayID] };
                id == self.display.id
            })
            .context("ScreenCaptureKit does not list the display")?;
        // SAFETY: `windows` is an NSArray<SCWindow>.
        let windows: Retained<NSArray<AnyObject>> = unsafe { msg_send![&*content, windows] };
        let excluded: Vec<Retained<AnyObject>> = windows
            .iter()
            .filter(|window| {
                // SAFETY: SCWindow.windowID is a CGWindowID.
                let id: u32 = unsafe { msg_send![&**window, windowID] };
                exclude.contains(&id)
            })
            .collect();
        let complete = excluded.len() >= exclude.len();
        let excluded = NSArray::from_retained_slice(&excluded);
        let filter_class = class(c"SCContentFilter").context("no SCContentFilter")?;
        // SAFETY: a documented ScreenCaptureKit initializer.
        let filter: Retained<AnyObject> = unsafe {
            msg_send![
                msg_send![filter_class, alloc],
                initWithDisplay: &*screen,
                excludingWindows: &*excluded
            ]
        };
        Ok((filter, complete))
    }
}

fn pixel_size(display: &Display, long_edge: u32) -> (usize, usize) {
    let (w, h) = (
        (display.width * display.scale).max(1.0),
        (display.height * display.scale).max(1.0),
    );
    let fit = (long_edge as f32 / w.max(h)).min(1.0);
    ((w * fit).round() as usize, (h * fit).round() as usize)
}

fn screenshot(filter: &AnyObject, width: usize, height: usize) -> anyhow::Result<CGImage> {
    let configuration_class =
        class(c"SCStreamConfiguration").context("no SCStreamConfiguration")?;
    let manager = class(c"SCScreenshotManager").context("no SCScreenshotManager")?;
    // SAFETY: documented ScreenCaptureKit setters.
    let configuration = unsafe {
        let configuration: Retained<AnyObject> = msg_send![configuration_class, new];
        let _: () = msg_send![&*configuration, setWidth: width];
        let _: () = msg_send![&*configuration, setHeight: height];
        // The pointer shows what the narration points at.
        let _: () = msg_send![&*configuration, setShowsCursor: Bool::YES];
        configuration
    };
    let (tx, rx) = sync_channel(1);
    let done = RcBlock::new(move |image: *mut c_void, error: *mut NSError| {
        let result = if image.is_null() {
            // SAFETY: a non-null error is a valid NSError for this call.
            Err(match unsafe { error.as_ref() } {
                Some(error) => failure(error, "ScreenCaptureKit could not capture"),
                None => anyhow!("ScreenCaptureKit returned no screenshot"),
            })
        } else {
            // SAFETY: the image is borrowed for this call; retain it before
            // handing it over.
            Ok(Sendable(unsafe {
                core_foundation::base::CFRetain(image.cast());
                <CGImage as foreign_types::ForeignType>::from_ptr(image.cast())
            }))
        };
        let _ = tx.try_send(result);
    });
    // SAFETY: the block matches the completion handler's signature.
    unsafe {
        let _: () = msg_send![
            manager,
            captureImageWithFilter: filter,
            configuration: &*configuration,
            completionHandler: &*done
        ];
    }
    rx.recv_timeout(CAPTURE_TIMEOUT)
        .map_err(|_| anyhow!("ScreenCaptureKit timed out capturing the screen"))?
        .map(|image| image.0)
}

fn shareable_content() -> anyhow::Result<Retained<AnyObject>> {
    let shareable = class(c"SCShareableContent").context("no SCShareableContent")?;
    let (tx, rx) = sync_channel(1);
    let done = RcBlock::new(move |content: *mut AnyObject, error: *mut NSError| {
        // SAFETY: both pointers are valid (or null) for this call.
        let result = match unsafe { Retained::retain(content) } {
            Some(content) => Ok(Sendable(content)),
            None => Err(match unsafe { error.as_ref() } {
                Some(error) => failure(error, "ScreenCaptureKit could not list the displays"),
                None => anyhow!("ScreenCaptureKit listed nothing"),
            }),
        };
        let _ = tx.try_send(result);
    });
    // SAFETY: the block matches the completion handler's signature.
    unsafe {
        let _: () = msg_send![
            shareable,
            getShareableContentExcludingDesktopWindows: Bool::YES,
            onScreenWindowsOnly: Bool::YES,
            completionHandler: &*done
        ];
    }
    rx.recv_timeout(CAPTURE_TIMEOUT)
        .map_err(|_| anyhow!("ScreenCaptureKit timed out listing the displays"))?
        .map(|content| content.0)
}

/// A whole CGImage as tightly packed opaque RGBA.
fn image_rgba(image: &CGImage) -> anyhow::Result<Image> {
    let (width, height) = (image.width(), image.height());
    ensure!(width > 0 && height > 0, "empty image");
    let space = CGColorSpace::create_device_rgb();
    let mut context = CGContext::create_bitmap_context(
        None,
        width,
        height,
        8,
        width * 4,
        &space,
        kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big,
    );
    let rect = CGRect::new(
        &CGPoint::new(0.0, 0.0),
        &CGSize::new(width as f64, height as f64),
    );
    context.draw_image(rect, image);
    let mut rgba = context.data().to_vec();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Ok(Image {
        width: width as u32,
        height: height as u32,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_sizes_fit_the_long_edge_and_never_upscale() {
        let retina = Display {
            id: 1,
            origin: Pt::default(),
            width: 1512.0,
            height: 982.0,
            scale: 2.0,
        };
        assert_eq!(pixel_size(&retina, 1920), (1920, 1247));
        let small = Display {
            scale: 1.0,
            ..retina
        };
        assert_eq!(pixel_size(&small, 1920), (1512, 982));
    }
}
