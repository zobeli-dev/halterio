//! macOS: ScreenCaptureKit capture of the main display and CGEvent input.
//!
//! Screen space is the main display's backing pixels (3024x1964 for a
//! 1512x982-point Retina panel), so zooms keep the panel's real detail. Events
//! are posted in points, the global display space whose origin is the main
//! display's top-left: [`Geometry::to_points`] divides by the backing scale.
//!
//! Privacy: looking needs Screen Recording and input needs Accessibility. The
//! engine is spawned detached from the app (`crate::managed`), so macOS
//! attributes both to Halterio.app. Without them capture fails with
//! [`MissingPermission`] instead of returning only the wallpaper, and no event
//! is posted (macOS would drop it silently).
//!
//! `CGPreflightScreenCaptureAccess` answers as of process launch, and the
//! engine outlives the app (including the app's "Quit & Reopen" after a
//! grant), while ScreenCaptureKit checks the grant on every call. So once
//! the user has turned Computer Use on, a preflight "no" is confirmed by
//! asking ScreenCaptureKit ([`capture_kit::allowed`]). Before that it is
//! never asked, because asking can show the system prompt.
//!
//! Capture uses `SCScreenshotManager` (macOS 14+), loaded at run time so the
//! app's macOS 12 minimum holds; older systems fall back to
//! `CGDisplayCreateImage`, also looked up at run time because newer SDKs have
//! removed it.

use std::ffi::{CStr, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail, ensure};
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::bundle::CFBundle;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::CFURL;
use core_graphics::access::ScreenCaptureAccess;
use core_graphics::base::{kCGBitmapByteOrder32Big, kCGImageAlphaPremultipliedLast};
use core_graphics::color_space::CGColorSpace;
use core_graphics::context::CGContext;
use core_graphics::display::{CGDirectDisplayID, CGDisplay};
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGKeyCode, CGMouseButton, EventField,
    ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::{CGPoint, CGRect, CGSize};
use core_graphics::image::CGImage;
use core_graphics::window::{
    copy_window_info, kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer,
    kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly, kCGWindowOwnerName,
    kCGWindowOwnerPID,
};
use foreign_types::ForeignType;

use super::action::{InputEvent, Key, Modifier, MouseButton, NamedKey};
use super::geometry::{ScreenPoint, ScreenRect};
use super::protected::TargetApp;
use super::{Desktop, MissingPermission, Permission, PermissionKind, Rgba};

/// Lines scrolled per wheel step, as one notch scrolls on Windows.
const LINES_PER_STEP: i32 = 3;
/// Two presses this close in time and place make a double-click.
const DOUBLE_CLICK_INTERVAL: Duration = Duration::from_millis(500);
const DOUBLE_CLICK_RADIUS: f64 = 4.0;
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(4);
/// How long an accessibility query may block on an unresponsive app.
const AX_TIMEOUT_SECONDS: f32 = 0.25;
/// `SCStreamErrorUserDeclined`: the user has not allowed Screen Recording.
const SC_USER_DECLINED: isize = -3801;

type AXUIElementRef = *const c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> bool;
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut i32) -> i32;
    fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, seconds: f32) -> i32;
    static kAXTrustedCheckOptionPrompt: CFStringRef;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> bool;
}

pub struct MacDesktop {
    input: Mutex<Input>,
    /// A capture succeeded since the last refusal: Screen Recording works even
    /// if `CGPreflightScreenCaptureAccess` still reports the state at launch.
    captured: AtomicBool,
    /// The user has turned Computer Use on in this process, so checking
    /// Screen Recording with ScreenCaptureKit may prompt.
    requested: AtomicBool,
}

/// What this backend holds down, so later events carry it.
#[derive(Default)]
struct Input {
    /// Modifier flags pressed by [`InputEvent::Key`] and not yet released.
    flags: CGEventFlags,
    /// Buttons pressed and not yet released; moves while one is held drag.
    held: Vec<MouseButton>,
    /// Where the pointer was last put, in points.
    pointer: Option<CGPoint>,
    /// The click count of the press in progress.
    pressing: i64,
    last_click: Option<LastClick>,
}

struct LastClick {
    button: MouseButton,
    at: CGPoint,
    up: Instant,
    count: i64,
}

impl MacDesktop {
    pub fn new() -> Self {
        MacDesktop {
            input: Mutex::new(Input::default()),
            captured: AtomicBool::new(false),
            requested: AtomicBool::new(false),
        }
    }
}

/// The main display: its global bounds in points and its backing pixels.
struct Geometry {
    id: CGDirectDisplayID,
    bounds: CGRect,
    width: u32,
    height: u32,
}

impl Geometry {
    fn main() -> anyhow::Result<Geometry> {
        let display = CGDisplay::main();
        let bounds = display.bounds();
        let mode = display
            .display_mode()
            .context("the main display has no display mode")?;
        let (width, height) = (mode.pixel_width() as u32, mode.pixel_height() as u32);
        ensure!(
            width > 0 && height > 0 && bounds.size.width > 0.0 && bounds.size.height > 0.0,
            "no main display"
        );
        Ok(Geometry {
            id: display.id,
            bounds,
            width,
            height,
        })
    }

    /// The point at the centre of screen pixel `p`.
    fn to_points(&self, p: ScreenPoint) -> CGPoint {
        let sx = self.bounds.size.width / self.width as f64;
        let sy = self.bounds.size.height / self.height as f64;
        CGPoint::new(
            self.bounds.origin.x + (p.x as f64 + 0.5) * sx,
            self.bounds.origin.y + (p.y as f64 + 0.5) * sy,
        )
    }
}

/// Pixels per point on the main display (2 on Retina).
pub(super) fn backing_scale() -> f64 {
    Geometry::main()
        .map(|main| main.width as f64 / main.bounds.size.width)
        .unwrap_or(2.0)
}

pub(super) fn event_error(_: ()) -> anyhow::Error {
    anyhow!("macOS could not create the input event")
}

pub(super) fn source() -> anyhow::Result<CGEventSource> {
    CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|_| anyhow!("macOS could not create an input event source"))
}

pub(super) fn accessibility_granted() -> bool {
    // SAFETY: a plain query of this process's trust.
    unsafe { AXIsProcessTrusted() }
}

/// Virtual key code, and the flags a hardware press of that key carries.
pub(super) fn named_key(key: NamedKey) -> anyhow::Result<(CGKeyCode, CGEventFlags)> {
    let function = CGEventFlags::CGEventFlagSecondaryFn;
    let arrow = function | CGEventFlags::CGEventFlagNumericPad;
    let none = CGEventFlags::CGEventFlagNull;
    Ok(match key {
        NamedKey::Enter => (0x24, none),
        NamedKey::Tab => (0x30, none),
        NamedKey::Space => (0x31, none),
        NamedKey::Backspace => (0x33, none),
        NamedKey::Escape => (0x35, none),
        NamedKey::CapsLock => (0x39, none),
        NamedKey::Delete => (0x75, function),
        NamedKey::Home => (0x73, function),
        NamedKey::End => (0x77, function),
        NamedKey::PageUp => (0x74, function),
        NamedKey::PageDown => (0x79, function),
        NamedKey::Left => (0x7B, arrow),
        NamedKey::Right => (0x7C, arrow),
        NamedKey::Down => (0x7D, arrow),
        NamedKey::Up => (0x7E, arrow),
        NamedKey::F(n) => {
            const F: [CGKeyCode; 20] = [
                0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F, 0x69, 0x6B,
                0x71, 0x6A, 0x40, 0x4F, 0x50, 0x5A,
            ];
            let code = F
                .get(n as usize - 1)
                .with_context(|| format!("f{n} has no key on a Mac (f1 to f20 do)"))?;
            (*code, function)
        }
        NamedKey::Insert => bail!("A Mac keyboard has no Insert key"),
        NamedKey::ContextMenu => bail!("A Mac keyboard has no menu key; right-click instead"),
        NamedKey::PrintScreen => {
            bail!("A Mac keyboard has no Print Screen key; cmd+shift+3 takes a screenshot")
        }
    })
}

pub(super) fn modifier_key(modifier: Modifier) -> (CGKeyCode, CGEventFlags) {
    match modifier {
        Modifier::Ctrl => (0x3B, CGEventFlags::CGEventFlagControl),
        Modifier::Shift => (0x38, CGEventFlags::CGEventFlagShift),
        Modifier::Alt => (0x3A, CGEventFlags::CGEventFlagAlternate),
        Modifier::Win => (0x37, CGEventFlags::CGEventFlagCommand),
    }
}

/// The ANSI (US) key for `c`, and whether it is typed with Shift. Shortcuts
/// name keys by these positions; text goes through [`InputEvent::Text`].
pub(super) fn character_key(c: char) -> Option<(CGKeyCode, bool)> {
    const SHIFTED: &[(char, char)] = &[
        ('!', '1'),
        ('@', '2'),
        ('#', '3'),
        ('$', '4'),
        ('%', '5'),
        ('^', '6'),
        ('&', '7'),
        ('*', '8'),
        ('(', '9'),
        (')', '0'),
        ('_', '-'),
        ('+', '='),
        ('{', '['),
        ('}', ']'),
        ('|', '\\'),
        (':', ';'),
        ('"', '\''),
        ('<', ','),
        ('>', '.'),
        ('?', '/'),
        ('~', '`'),
    ];
    let (base, shift) = match SHIFTED.iter().find(|(shifted, _)| *shifted == c) {
        Some((_, base)) => (*base, true),
        None if c.is_ascii_uppercase() => (c.to_ascii_lowercase(), true),
        None => (c, false),
    };
    let code = match base {
        'a' => 0x00,
        's' => 0x01,
        'd' => 0x02,
        'f' => 0x03,
        'h' => 0x04,
        'g' => 0x05,
        'z' => 0x06,
        'x' => 0x07,
        'c' => 0x08,
        'v' => 0x09,
        'b' => 0x0B,
        'q' => 0x0C,
        'w' => 0x0D,
        'e' => 0x0E,
        'r' => 0x0F,
        'y' => 0x10,
        't' => 0x11,
        '1' => 0x12,
        '2' => 0x13,
        '3' => 0x14,
        '4' => 0x15,
        '6' => 0x16,
        '5' => 0x17,
        '=' => 0x18,
        '9' => 0x19,
        '7' => 0x1A,
        '-' => 0x1B,
        '8' => 0x1C,
        '0' => 0x1D,
        ']' => 0x1E,
        'o' => 0x1F,
        'u' => 0x20,
        '[' => 0x21,
        'i' => 0x22,
        'p' => 0x23,
        'l' => 0x25,
        'j' => 0x26,
        '\'' => 0x27,
        'k' => 0x28,
        ';' => 0x29,
        '\\' => 0x2A,
        ',' => 0x2B,
        '/' => 0x2C,
        'n' => 0x2D,
        'm' => 0x2E,
        '.' => 0x2F,
        '`' => 0x32,
        _ => return None,
    };
    Some((code, shift))
}

pub(super) fn utf16(c: char) -> Vec<u16> {
    let mut units = [0u16; 2];
    c.encode_utf16(&mut units).to_vec()
}

impl MacDesktop {
    fn mouse(
        &self,
        input: &Input,
        kind: CGEventType,
        at: CGPoint,
        button: CGMouseButton,
    ) -> anyhow::Result<CGEvent> {
        let event = CGEvent::new_mouse_event(source()?, kind, at, button).map_err(event_error)?;
        event.set_flags(input.flags);
        Ok(event)
    }

    fn pointer(&self, input: &Input) -> anyhow::Result<CGPoint> {
        match input.pointer {
            Some(at) => Ok(at),
            None => Ok(CGEvent::new(source()?).map_err(event_error)?.location()),
        }
    }

    fn move_to(&self, input: &mut Input, p: ScreenPoint) -> anyhow::Result<()> {
        let at = Geometry::main()?.to_points(p);
        let (kind, button) = match input.held.last() {
            None => (CGEventType::MouseMoved, CGMouseButton::Left),
            Some(MouseButton::Left) => (CGEventType::LeftMouseDragged, CGMouseButton::Left),
            Some(MouseButton::Right) => (CGEventType::RightMouseDragged, CGMouseButton::Right),
            Some(MouseButton::Middle) => (CGEventType::OtherMouseDragged, CGMouseButton::Center),
        };
        self.mouse(input, kind, at, button)?
            .post(CGEventTapLocation::HID);
        input.pointer = Some(at);
        Ok(())
    }

    fn button(&self, input: &mut Input, button: MouseButton, down: bool) -> anyhow::Result<()> {
        let at = self.pointer(input)?;
        let (kind, cg_button) = match (button, down) {
            (MouseButton::Left, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left),
            (MouseButton::Left, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left),
            (MouseButton::Right, true) => (CGEventType::RightMouseDown, CGMouseButton::Right),
            (MouseButton::Right, false) => (CGEventType::RightMouseUp, CGMouseButton::Right),
            (MouseButton::Middle, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center),
            (MouseButton::Middle, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center),
        };
        if down {
            // macOS counts clicks from the event's click state, not from
            // timing: a second press soon after, in the same place, says 2.
            input.pressing = match &input.last_click {
                Some(last)
                    if last.button == button
                        && last.up.elapsed() <= DOUBLE_CLICK_INTERVAL
                        && (last.at.x - at.x).hypot(last.at.y - at.y) <= DOUBLE_CLICK_RADIUS =>
                {
                    last.count + 1
                }
                _ => 1,
            };
        }
        let event = self.mouse(input, kind, at, cg_button)?;
        event.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, input.pressing.max(1));
        event.post(CGEventTapLocation::HID);
        if down {
            input.held.retain(|held| *held != button);
            input.held.push(button);
        } else {
            input.held.retain(|held| *held != button);
            input.last_click = Some(LastClick {
                button,
                at,
                up: Instant::now(),
                count: input.pressing.max(1),
            });
        }
        Ok(())
    }

    fn key(&self, input: &mut Input, key: Key, down: bool) -> anyhow::Result<()> {
        if let Key::Modifier(modifier) = key {
            let (code, flag) = modifier_key(modifier);
            input.flags.set(flag, down);
            let event = CGEvent::new_keyboard_event(source()?, code, down).map_err(event_error)?;
            event.set_type(CGEventType::FlagsChanged);
            event.set_flags(input.flags);
            event.post(CGEventTapLocation::HID);
            return Ok(());
        }
        let (code, mut flags, text) = match key {
            Key::Named(named) => {
                let (code, flags) = named_key(named)?;
                (code, flags, None)
            }
            Key::Char(c) => {
                let (code, shift) = character_key(c).with_context(|| {
                    format!(
                        "`{c}` has no key on a US keyboard; use a type action to enter it as text"
                    )
                })?;
                let flags = if shift {
                    CGEventFlags::CGEventFlagShift
                } else {
                    CGEventFlags::CGEventFlagNull
                };
                (code, flags, Some(c))
            }
            Key::Modifier(_) => unreachable!("handled above"),
        };
        flags |= input.flags;
        let event = CGEvent::new_keyboard_event(source()?, code, down).map_err(event_error)?;
        event.set_flags(flags);
        let shortcut = CGEventFlags::CGEventFlagCommand
            | CGEventFlags::CGEventFlagControl
            | CGEventFlags::CGEventFlagAlternate;
        if let Some(c) = text.filter(|_| !flags.intersects(shortcut)) {
            // A plain key press means its character on any layout.
            event.set_string_from_utf16_unchecked(&utf16(c));
        }
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    /// One character as text: a key event that carries the character itself,
    /// so the keyboard layout and held modifiers do not change it.
    fn text(&self, c: char) -> anyhow::Result<()> {
        let units = utf16(c);
        for down in [true, false] {
            let event = CGEvent::new_keyboard_event(source()?, 0, down).map_err(event_error)?;
            event.set_flags(CGEventFlags::CGEventFlagNull);
            event.set_string_from_utf16_unchecked(&units);
            event.post(CGEventTapLocation::HID);
        }
        Ok(())
    }

    fn wheel(&self, input: &Input, vertical: i32, horizontal: i32) -> anyhow::Result<()> {
        // Positive wheel 1 scrolls up; positive wheel 2 scrolls left.
        let event = CGEvent::new_scroll_event(
            source()?,
            ScrollEventUnit::LINE,
            2,
            vertical * LINES_PER_STEP,
            -horizontal * LINES_PER_STEP,
            0,
        )
        .map_err(event_error)?;
        event.set_flags(input.flags);
        event.post(CGEventTapLocation::HID);
        Ok(())
    }
}

impl MacDesktop {
    fn screen_recording(&self) -> bool {
        if self.captured.load(Ordering::SeqCst) || ScreenCaptureAccess.preflight() {
            return true;
        }
        if !self.requested.load(Ordering::SeqCst) || !capture_kit::available() {
            return false;
        }
        let allowed = capture_kit::allowed();
        if allowed {
            self.captured.store(true, Ordering::SeqCst);
        }
        allowed
    }
}

impl Desktop for MacDesktop {
    fn display(&self) -> anyhow::Result<ScreenRect> {
        let main = Geometry::main()?;
        Ok(ScreenRect {
            x: 0,
            y: 0,
            width: main.width,
            height: main.height,
        })
    }

    fn capture(&self, region: ScreenRect) -> anyhow::Result<Rgba> {
        let main = Geometry::main()?;
        let image = if capture_kit::available() {
            capture_kit::capture(main.id, main.width as usize, main.height as usize)
        } else {
            legacy_capture(main.id)
        };
        let image = match image {
            Ok(image) => image,
            Err(error) => {
                if error.downcast_ref::<MissingPermission>().is_some() {
                    self.captured.store(false, Ordering::SeqCst);
                }
                return Err(error);
            }
        };
        self.captured.store(true, Ordering::SeqCst);
        crop(&image, &main, region)
    }

    fn send(&self, event: &InputEvent) -> anyhow::Result<()> {
        if !accessibility_granted() {
            return Err(MissingPermission(PermissionKind::Accessibility).into());
        }
        let mut input = self.input.lock().unwrap();
        match event {
            InputEvent::MoveTo(p) => self.move_to(&mut input, *p),
            InputEvent::Button { button, down } => self.button(&mut input, *button, *down),
            InputEvent::Wheel {
                vertical,
                horizontal,
            } => self.wheel(&input, *vertical, *horizontal),
            InputEvent::Key { key, down } => self.key(&mut input, *key, *down),
            InputEvent::Text(c) => self.text(*c),
            InputEvent::Pause(_) => Ok(()),
        }
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission {
                kind: PermissionKind::ScreenRecording,
                granted: self.screen_recording(),
            },
            Permission {
                kind: PermissionKind::Accessibility,
                granted: accessibility_granted(),
            },
        ]
    }

    fn request_permissions(&self) {
        self.requested.store(true, Ordering::SeqCst);
        if !ScreenCaptureAccess.preflight() {
            // Adds Halterio to the Screen Recording list and, the first time
            // only, shows the system prompt.
            let _ = ScreenCaptureAccess.request();
        }
        if !accessibility_granted() {
            // SAFETY: the static is a CFString constant; the dictionary lives
            // for the call.
            unsafe {
                let options = CFDictionary::from_CFType_pairs(&[(
                    CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt),
                    CFBoolean::true_value(),
                )]);
                AXIsProcessTrustedWithOptions(options.as_CFTypeRef());
            }
        }
    }

    fn target(&self, at: Option<ScreenPoint>) -> Option<TargetApp> {
        let pid = match at {
            Some(p) => match window_owner_at(Geometry::main().ok()?.to_points(p))? {
                // The menu bar shows the focused app's menus.
                Owner::WindowServer => focused_pid()?,
                Owner::App { pid, .. } => pid,
            },
            None => focused_pid()?,
        };
        Some(app_for_pid(pid))
    }

    fn secure_input(&self) -> bool {
        // SAFETY: a plain query of the session's keyboard state.
        unsafe { IsSecureEventInputEnabled() }
    }

    fn target_at(&self, x: f64, y: f64) -> Option<TargetApp> {
        let pid = match window_owner_at(CGPoint::new(x, y))? {
            Owner::WindowServer => focused_pid()?,
            Owner::App { pid, .. } => pid,
        };
        Some(app_for_pid(pid))
    }

    fn clipboard_concealed(&self) -> bool {
        pasteboard::concealed()
    }
}

/// Draw `region` of the display image into tightly packed RGBA. CG's origin
/// is bottom-left, so the image is placed for the region's top-left pixel to
/// land on the bitmap's first row.
fn crop(image: &CGImage, main: &Geometry, region: ScreenRect) -> anyhow::Result<Rgba> {
    let (width, height) = (region.width as usize, region.height as usize);
    ensure!(width > 0 && height > 0, "empty capture region");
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
    let placed = CGRect::new(
        &CGPoint::new(
            -(region.x as f64),
            region.y as f64 + height as f64 - main.height as f64,
        ),
        &CGSize::new(main.width as f64, main.height as f64),
    );
    context.draw_image(placed, image);
    let mut data = context.data().to_vec();
    for pixel in data.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Rgba::new(region.width, region.height, data).context("capture")
}

/// A whole CGImage as tightly packed opaque RGBA.
pub(super) fn image_rgba(image: &CGImage) -> anyhow::Result<Rgba> {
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
    let mut data = context.data().to_vec();
    for pixel in data.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Rgba::new(width as u32, height as u32, data).context("capture")
}

fn legacy_capture(display: CGDirectDisplayID) -> anyhow::Result<CGImage> {
    type CreateImage = unsafe extern "C" fn(CGDirectDisplayID) -> *mut c_void;
    static CREATE_IMAGE: OnceLock<Option<CreateImage>> = OnceLock::new();
    // Without Screen Recording this call returns only the wallpaper and the
    // menu bar rather than failing.
    if !ScreenCaptureAccess.preflight() {
        return Err(MissingPermission(PermissionKind::ScreenRecording).into());
    }
    let create = CREATE_IMAGE
        .get_or_init(|| {
            // SAFETY: looks a symbol up in the loaded CoreGraphics image.
            let symbol =
                unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"CGDisplayCreateImage".as_ptr()) };
            // SAFETY: CGDisplayCreateImage has this signature.
            (!symbol.is_null())
                .then(|| unsafe { std::mem::transmute::<*mut c_void, CreateImage>(symbol) })
        })
        .context("this macOS has neither ScreenCaptureKit screenshots nor CGDisplayCreateImage")?;
    // SAFETY: returns a +1 CGImage or null.
    let image = unsafe { create(display) };
    ensure!(!image.is_null(), "the main display could not be captured");
    // SAFETY: takes ownership of the +1 reference.
    Ok(unsafe { CGImage::from_ptr(image.cast()) })
}

/// ScreenCaptureKit screenshots of the main display and of single windows.
pub(super) mod capture_kit {
    use std::sync::mpsc::sync_channel;

    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2_foundation::{NSArray, NSError};

    use super::*;

    /// Moves Objective-C results from ScreenCaptureKit's queue to the caller.
    struct Sendable<T>(T);
    // SAFETY: each value is handed over once and only used by the receiver.
    unsafe impl<T> Send for Sendable<T> {}

    fn class(name: &CStr) -> Option<&'static AnyClass> {
        AnyClass::get(name)
    }

    pub fn available() -> bool {
        static AVAILABLE: OnceLock<bool> = OnceLock::new();
        *AVAILABLE.get_or_init(|| {
            // SAFETY: loads a system framework; never unloaded.
            let loaded = unsafe {
                !libc::dlopen(
                    c"/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit"
                        .as_ptr(),
                    libc::RTLD_LAZY,
                )
                .is_null()
            };
            // The screenshot manager arrived in macOS 14.
            loaded && class(c"SCScreenshotManager").is_some()
        })
    }

    /// Screen Recording as ScreenCaptureKit sees it now: listing the
    /// displays succeeds only while it is granted.
    pub fn allowed() -> bool {
        autoreleasepool(|_| shareable_content(true).is_ok())
    }

    fn failure(error: &NSError, doing: &str) -> anyhow::Error {
        if error.code() == SC_USER_DECLINED {
            return MissingPermission(PermissionKind::ScreenRecording).into();
        }
        anyhow!("{doing}: {}", error.localizedDescription())
    }

    pub fn capture(
        display: CGDirectDisplayID,
        width: usize,
        height: usize,
    ) -> anyhow::Result<CGImage> {
        autoreleasepool(|_| {
            let content = shareable_content(true)?;
            // SAFETY: `displays` is an NSArray<SCDisplay>.
            let displays: Retained<NSArray<AnyObject>> = unsafe { msg_send![&*content, displays] };
            let screen = displays
                .iter()
                .find(|candidate| {
                    // SAFETY: SCDisplay.displayID is a CGDirectDisplayID.
                    let id: u32 = unsafe { msg_send![&**candidate, displayID] };
                    id == display
                })
                .context("ScreenCaptureKit does not list the main display")?;
            let filter_class = class(c"SCContentFilter").context("no SCContentFilter")?;
            let none = NSArray::<AnyObject>::new();
            // SAFETY: a documented ScreenCaptureKit initializer.
            let filter: Retained<AnyObject> = unsafe {
                msg_send![
                    msg_send![filter_class, alloc],
                    initWithDisplay: &*screen,
                    excludingWindows: &*none
                ]
            };
            screenshot(&filter, width, height)
        })
    }

    /// One window, wherever it is: behind others, or on another Space.
    /// `width` and `height` are the image size in pixels.
    pub fn window(id: u32, width: usize, height: usize) -> anyhow::Result<CGImage> {
        anyhow::ensure!(
            available(),
            "window capture needs ScreenCaptureKit screenshots (macOS 14 or later)"
        );
        autoreleasepool(|_| {
            let content = shareable_content(false)?;
            // SAFETY: `windows` is an NSArray<SCWindow>.
            let windows: Retained<NSArray<AnyObject>> = unsafe { msg_send![&*content, windows] };
            let window = windows
                .iter()
                .find(|candidate| {
                    // SAFETY: SCWindow.windowID is a CGWindowID.
                    let found: u32 = unsafe { msg_send![&**candidate, windowID] };
                    found == id
                })
                .context("ScreenCaptureKit does not list the app's window")?;
            let filter_class = class(c"SCContentFilter").context("no SCContentFilter")?;
            // SAFETY: a documented ScreenCaptureKit initializer.
            let filter: Retained<AnyObject> = unsafe {
                msg_send![
                    msg_send![filter_class, alloc],
                    initWithDesktopIndependentWindow: &*window
                ]
            };
            screenshot(&filter, width, height)
        })
    }

    fn screenshot(filter: &AnyObject, width: usize, height: usize) -> anyhow::Result<CGImage> {
        {
            let configuration_class =
                class(c"SCStreamConfiguration").context("no SCStreamConfiguration")?;
            let manager = class(c"SCScreenshotManager").context("no SCScreenshotManager")?;
            // SAFETY: documented ScreenCaptureKit setters.
            let configuration = unsafe {
                let configuration: Retained<AnyObject> = msg_send![configuration_class, new];
                let _: () = msg_send![&*configuration, setWidth: width];
                let _: () = msg_send![&*configuration, setHeight: height];
                let _: () = msg_send![&*configuration, setShowsCursor: Bool::NO];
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
                    // SAFETY: the image is borrowed for this call; retain it
                    // before handing it over.
                    Ok(Sendable(unsafe { CGImage::from_ptr_retained(image) }))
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
    }

    fn shareable_content(on_screen_only: bool) -> anyhow::Result<Retained<AnyObject>> {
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
                getShareableContentExcludingDesktopWindows: Bool::NO,
                onScreenWindowsOnly: Bool::new(on_screen_only),
                completionHandler: &*done
            ];
        }
        rx.recv_timeout(CAPTURE_TIMEOUT)
            .map_err(|_| anyhow!("ScreenCaptureKit timed out listing the displays"))?
            .map(|content| content.0)
    }
}

trait FromPtrRetained {
    /// Wrap a borrowed CGImage reference, taking a reference of our own.
    unsafe fn from_ptr_retained(image: *mut c_void) -> CGImage;
}

impl FromPtrRetained for CGImage {
    unsafe fn from_ptr_retained(image: *mut c_void) -> CGImage {
        // SAFETY: the caller passes a valid CGImageRef.
        unsafe {
            core_foundation::base::CFRetain(image.cast());
            CGImage::from_ptr(image.cast())
        }
    }
}

enum Owner {
    /// The menu bar and other system-drawn windows.
    WindowServer,
    App {
        pid: i32,
    },
}

pub(super) fn dictionary_value(dict: &CFDictionary, key: CFStringRef) -> Option<CFType> {
    let value = dict.find(key.cast::<c_void>())?;
    // SAFETY: values in a window-info dictionary are CF objects it owns.
    Some(unsafe { CFType::wrap_under_get_rule(*value as CFTypeRef) })
}

pub(super) fn dictionary_number(dict: &CFDictionary, key: CFStringRef) -> Option<CFNumber> {
    dictionary_value(dict, key)?.downcast::<CFNumber>()
}

/// The owner of the frontmost visible window under `at` (points), if any.
fn window_owner_at(at: CGPoint) -> Option<Owner> {
    let windows = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    )?;
    // Front to back.
    for item in windows.iter() {
        // SAFETY: the array holds window-info dictionaries.
        let item = unsafe { CFType::wrap_under_get_rule(*item as CFTypeRef) };
        let Some(dict) = item.downcast::<CFDictionary>() else {
            continue;
        };
        // SAFETY: the key statics are CFString constants.
        let (alpha, bounds, pid, owner) = unsafe {
            (
                dictionary_number(&dict, kCGWindowAlpha).and_then(|n| n.to_f64()),
                dictionary_value(&dict, kCGWindowBounds)
                    .and_then(|v| v.downcast::<CFDictionary>())
                    .and_then(|b| CGRect::from_dict_representation(&b)),
                dictionary_number(&dict, kCGWindowOwnerPID).and_then(|n| n.to_i32()),
                dictionary_value(&dict, kCGWindowOwnerName)
                    .and_then(|v| v.downcast::<CFString>())
                    .map(|s| s.to_string()),
            )
        };
        let (Some(bounds), Some(pid)) = (bounds, pid) else {
            continue;
        };
        if alpha.is_some_and(|a| a <= 0.0) || !bounds.contains(&at) {
            continue;
        }
        if owner.as_deref() == Some("Window Server") {
            return Some(Owner::WindowServer);
        }
        return Some(Owner::App { pid });
    }
    None
}

/// The app that receives typing: the accessibility focus, else the owner of
/// the frontmost normal window.
pub(super) fn focused_pid() -> Option<i32> {
    if accessibility_granted() {
        // SAFETY: standard AX calls; every created or copied ref is released.
        unsafe {
            let system = AXUIElementCreateSystemWide();
            if !system.is_null() {
                AXUIElementSetMessagingTimeout(system, AX_TIMEOUT_SECONDS);
                let attribute = CFString::from_static_string("AXFocusedApplication");
                let mut app: CFTypeRef = std::ptr::null();
                let status = AXUIElementCopyAttributeValue(
                    system,
                    attribute.as_concrete_TypeRef(),
                    &mut app,
                );
                core_foundation::base::CFRelease(system);
                if status == 0 && !app.is_null() {
                    let mut pid = 0;
                    let found = AXUIElementGetPid(app, &mut pid) == 0;
                    core_foundation::base::CFRelease(app);
                    if found && pid > 0 {
                        return Some(pid);
                    }
                }
            }
        }
    }
    let windows = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    )?;
    windows.iter().find_map(|item| {
        // SAFETY: as in `window_owner_at`.
        let item = unsafe { CFType::wrap_under_get_rule(*item as CFTypeRef) };
        let dict = item.downcast::<CFDictionary>()?;
        let layer = unsafe { dictionary_number(&dict, kCGWindowLayer) }?.to_i64()?;
        (layer == 0)
            .then(|| unsafe { dictionary_number(&dict, kCGWindowOwnerPID) }?.to_i32())
            .flatten()
    })
}

pub(super) fn executable(pid: i32) -> Option<PathBuf> {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is as large as the call allows.
    let len = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if len <= 0 {
        return None;
    }
    buffer.truncate(len as usize);
    Some(PathBuf::from(String::from_utf8(buffer).ok()?))
}

/// The outermost `.app` containing `path`: the app a helper belongs to.
pub(super) fn app_bundle(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .filter(|dir| dir.extension().is_some_and(|ext| ext == "app"))
        .last()
        .map(Path::to_path_buf)
}

pub(super) fn bundle_string(bundle: &CFBundle, key: &'static str) -> Option<String> {
    bundle
        .info_dictionary()
        .find(CFString::from_static_string(key))
        .and_then(|value| value.downcast::<CFString>())
        .map(|value| value.to_string())
}

/// What password managers put on the pasteboard.
mod pasteboard {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::{NSArray, NSString};

    // Links AppKit, which holds NSPasteboard.
    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}

    /// The types password managers set to mark a copied secret
    /// (nspasteboard.org). If the pasteboard can't be read, say so: this
    /// guards a password, so not knowing counts as concealed.
    pub(super) fn concealed() -> bool {
        let Some(class) = AnyClass::get(c"NSPasteboard") else {
            return true;
        };
        // SAFETY: `generalPasteboard` takes nothing and returns an object or nil.
        let board: Option<Retained<AnyObject>> = unsafe { msg_send![class, generalPasteboard] };
        board.is_none_or(|board| marked(&board))
    }

    fn marked(board: &AnyObject) -> bool {
        const MARKS: [&str; 3] = [
            "org.nspasteboard.ConcealedType",
            "com.agilebits.onepassword",
            "com.apple.keychain.secure",
        ];
        // SAFETY: `types` takes nothing and returns an array of strings or nil.
        let types: Option<Retained<NSArray<NSString>>> = unsafe { msg_send![board, types] };
        // An empty pasteboard has no types, and nothing to protect.
        types.is_some_and(|types| {
            types
                .iter()
                .any(|kind| MARKS.iter().any(|mark| kind.to_string() == *mark))
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A private pasteboard, so the user's clipboard is never touched.
        fn board_with(kinds: &[&str]) -> Retained<AnyObject> {
            let class = AnyClass::get(c"NSPasteboard").expect("AppKit is linked");
            let names: Vec<Retained<NSString>> =
                kinds.iter().map(|k| NSString::from_str(k)).collect();
            let names: Vec<&NSString> = names.iter().map(|name| &**name).collect();
            let types = NSArray::from_slice(&names);
            // SAFETY: documented NSPasteboard calls, with a valid array and no owner.
            unsafe {
                let board: Option<Retained<AnyObject>> = msg_send![class, pasteboardWithUniqueName];
                let board = board.expect("a private pasteboard");
                let _: isize = msg_send![&*board, declareTypes: &*types, owner: None::<&AnyObject>];
                board
            }
        }

        fn release(board: Retained<AnyObject>) {
            // SAFETY: a pasteboard made above, not used after this.
            let _: () = unsafe { msg_send![&*board, releaseGlobally] };
        }

        #[test]
        fn a_password_managers_mark_is_recognized() {
            for mark in [
                "org.nspasteboard.ConcealedType",
                "com.agilebits.onepassword",
            ] {
                let board = board_with(&["public.utf8-plain-text", mark]);
                assert!(marked(&board), "{mark}");
                release(board);
            }
        }

        #[test]
        fn plain_text_is_not_a_secret() {
            let board = board_with(&["public.utf8-plain-text"]);
            assert!(!marked(&board));
            release(board);
        }
    }
}

pub(super) fn app_for_pid(pid: i32) -> TargetApp {
    static OWN_BUNDLE: OnceLock<Option<PathBuf>> = OnceLock::new();
    let own_bundle = OWN_BUNDLE.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| app_bundle(&exe))
    });
    let path = executable(pid);
    let bundle_path = path.as_deref().and_then(app_bundle);
    let bundle = bundle_path
        .as_deref()
        .and_then(|dir| CFURL::from_path(dir, true))
        .and_then(CFBundle::new);
    let bundle_id = bundle
        .as_ref()
        .and_then(|b| bundle_string(b, "CFBundleIdentifier"));
    let file_name = path
        .as_deref()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());
    let name = bundle
        .as_ref()
        .and_then(|b| {
            bundle_string(b, "CFBundleDisplayName").or_else(|| bundle_string(b, "CFBundleName"))
        })
        .or_else(|| file_name.clone())
        .unwrap_or_else(|| format!("process {pid}"));
    let own = pid == std::process::id() as i32
        || (bundle_path.is_some() && bundle_path == *own_bundle)
        || bundle_id
            .as_deref()
            .is_some_and(|id| id.starts_with("dev.halterio."))
        || matches!(
            file_name.as_deref(),
            Some("halterio" | "halterio-engine" | "Halterio Engine")
        );
    TargetApp {
        name,
        id: bundle_id,
        own,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_pixels_map_to_the_centre_of_their_points() {
        let retina = Geometry {
            id: 1,
            bounds: CGRect::new(&CGPoint::new(0.0, 0.0), &CGSize::new(1512.0, 982.0)),
            width: 3024,
            height: 1964,
        };
        let at = retina.to_points(ScreenPoint { x: 0, y: 0 });
        assert_eq!((at.x, at.y), (0.25, 0.25));
        let at = retina.to_points(ScreenPoint { x: 3023, y: 1963 });
        assert_eq!((at.x, at.y), (1511.75, 981.75));
    }

    #[test]
    fn shortcut_characters_use_ansi_positions() {
        assert_eq!(character_key('s'), Some((0x01, false)));
        assert_eq!(character_key('?'), Some((0x2C, true)));
        assert_eq!(character_key('Z'), Some((0x06, true)));
        assert_eq!(character_key('é'), None);
        assert!(named_key(NamedKey::F(12)).is_ok());
        assert!(named_key(NamedKey::F(21)).is_err());
        assert!(named_key(NamedKey::Insert).is_err());
        let (_, arrow) = named_key(NamedKey::Left).unwrap();
        assert!(arrow.contains(CGEventFlags::CGEventFlagNumericPad));
    }

    #[test]
    fn helpers_belong_to_the_outermost_app() {
        let helper = Path::new(
            "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework\
             /Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper",
        );
        assert_eq!(
            app_bundle(helper).as_deref(),
            Some(Path::new("/Applications/Google Chrome.app"))
        );
        assert_eq!(app_bundle(Path::new("/usr/bin/login")), None);
    }

    /// Moves the pointer (no clicks or keys) and puts it back:
    /// `cargo test -p halterio-engine --lib computer_use::macos -- --ignored --nocapture`
    #[test]
    #[ignore = "moves the live pointer"]
    fn live_pointer_lands_on_the_mapped_point() {
        let desktop = MacDesktop::new();
        let here = || CGEvent::new(source().unwrap()).unwrap().location();
        let start = here();
        let main = Geometry::main().unwrap();
        let target = ScreenPoint {
            x: main.width as i32 / 3,
            y: main.height as i32 / 3,
        };
        desktop.send(&InputEvent::MoveTo(target)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let landed = here();
        let expected = main.to_points(target);
        println!("moved to {landed:?}, expected {expected:?}");
        let mut input = desktop.input.lock().unwrap();
        input.pointer = None;
        let back = CGEvent::new_mouse_event(
            source().unwrap(),
            CGEventType::MouseMoved,
            start,
            CGMouseButton::Left,
        )
        .unwrap();
        back.post(CGEventTapLocation::HID);
        assert!((landed.x - expected.x).abs() <= 1.0 && (landed.y - expected.y).abs() <= 1.0);
    }

    /// Reads the live system without sending input:
    /// `cargo test -p halterio-engine --lib computer_use::macos -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the live desktop"]
    fn live_lookups() {
        let desktop = MacDesktop::new();
        println!("display: {:?}", desktop.display().unwrap());
        println!("permissions: {:?}", desktop.permissions());
        println!("secure input: {}", desktop.secure_input());
        println!("focused: {:?}", desktop.target(None));
        let screen = desktop.display().unwrap();
        for (x, y) in [
            (10, 10),
            (screen.width as i32 / 2, screen.height as i32 / 2),
        ] {
            println!(
                "at ({x}, {y}): {:?}",
                desktop.target(Some(ScreenPoint { x, y }))
            );
        }
        println!("this process: {:?}", app_for_pid(std::process::id() as i32));
        let started = Instant::now();
        let pixels = desktop.capture(screen).unwrap();
        println!(
            "capture {}x{} in {:?}",
            pixels.width,
            pixels.height,
            started.elapsed()
        );
    }
}
