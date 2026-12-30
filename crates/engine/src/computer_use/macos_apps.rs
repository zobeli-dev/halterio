//! macOS app mode ([`super::apps`]): one app's window through the
//! accessibility API, without its window coming forward.
//!
//! - The tree comes from the app's focused (else main) window, its open
//!   context menus, and its menu bar (top-level items, plus the one menu the
//!   agent opened, listed without opening it on screen).
//! - The image is a ScreenCaptureKit capture of that one window, which works
//!   while other windows cover it.
//! - Clicks press, focus or select the element (`AXPress`, `AXFocused`,
//!   `AXSelected`); a point resolves to the element under it. Right-clicks
//!   use `AXShowMenu`, double-clicks `AXOpen`.
//! - Typing and plain keys are key events posted to the app's process
//!   (`CGEventPostToPid`), which leaves the user's keyboard focus alone.
//!   macOS only routes shortcuts to the active app, so a Command or Control
//!   shortcut presses the menu item that owns it instead.
//! - Scrolling sets the scroll bar's value.
//!
//! What has no such route (canvases, drags, raw mouse input) fails with
//! [`Foreground`]; macOS ignores mouse events posted to a background app.

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, CFTypeID, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::bundle::CFBundle;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::CFURL;
use core_graphics::event::{CGEvent, CGEventFlags};
use core_graphics::geometry::{CGPoint, CGRect, CGSize};
use core_graphics::window::{
    copy_window_info, kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer,
    kCGWindowListExcludeDesktopElements, kCGWindowListOptionAll, kCGWindowNumber,
    kCGWindowOwnerPID,
};

use super::action::{Chord, Key, Modifier, MouseButton, ScrollDirection};
use super::apps::{
    AppDesktop, AppRef, AppSummary, Foreground, Handle, MAX_NODES, Node, Performed, SecureField,
    Snapshot, Step,
};
use super::macos::{
    accessibility_granted, app_bundle, app_for_pid, backing_scale, bundle_string, capture_kit,
    character_key, dictionary_number, dictionary_value, event_error, executable, focused_pid,
    image_rgba, modifier_key, named_key, source, utf16,
};
use super::protected::TargetApp;
use super::{MissingPermission, PermissionKind, Rgba};

type AXUIElementRef = *const c_void;
type AXError = i32;
const AX_SUCCESS: AXError = 0;
/// `kAXValueCGPointType`, `kAXValueCGSizeType`, `kAXValueAXErrorType`.
const AX_POINT: u32 = 1;
const AX_SIZE: u32 = 2;
const AX_ERROR: u32 = 5;
/// How long one accessibility call may block on a busy app.
const AX_TIMEOUT_SECONDS: f32 = 1.0;
/// The whole tree walk stops here and lists what it has.
const WALK_BUDGET: Duration = Duration::from_secs(4);
const MAX_DEPTH: usize = 60;
/// Biggest side of a window image, in pixels.
const MAX_IMAGE_SIDE: f64 = 2_560.0;
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(10);
/// Where installed apps live, searched by name.
const APP_DIRS: &[&str] = &[
    "/Applications",
    "/Applications/Utilities",
    "/System/Applications",
    "/System/Applications/Utilities",
    "/System/Library/CoreServices/Applications",
];

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFNullGetTypeID() -> CFTypeID;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    fn AXUIElementCopyMultipleAttributeValues(
        element: AXUIElementRef,
        attributes: CFArrayRef,
        options: u32,
        values: *mut CFArrayRef,
    ) -> AXError;
    fn AXUIElementCopyActionNames(element: AXUIElementRef, names: *mut CFArrayRef) -> AXError;
    fn AXUIElementPerformAction(element: AXUIElementRef, action: CFStringRef) -> AXError;
    fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> AXError;
    fn AXUIElementCopyElementAtPosition(
        application: AXUIElementRef,
        x: f32,
        y: f32,
        element: *mut AXUIElementRef,
    ) -> AXError;
    fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, seconds: f32) -> AXError;
    fn AXUIElementGetTypeID() -> CFTypeID;
    fn AXValueGetTypeID() -> CFTypeID;
    fn AXValueGetType(value: CFTypeRef) -> u32;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> bool;
}

/// A retained `AXUIElement`.
#[derive(Clone)]
struct Element(CFType);

// SAFETY: AXUIElement is an immutable CF reference; the accessibility API may
// be called with it from any thread.
unsafe impl Send for Element {}
unsafe impl Sync for Element {}

fn cf_string(name: &str) -> CFString {
    CFString::new(name)
}

impl Element {
    /// Takes a +1 reference.
    unsafe fn from_create(raw: AXUIElementRef) -> Option<Element> {
        // SAFETY: the caller passes an owned reference or null.
        (!raw.is_null()).then(|| Element(unsafe { CFType::wrap_under_create_rule(raw) }))
    }

    fn application(pid: i32) -> Element {
        // SAFETY: creating an application element never fails for a pid.
        let app = unsafe { Element::from_create(AXUIElementCreateApplication(pid)) }
            .expect("AXUIElementCreateApplication");
        // SAFETY: a valid element.
        unsafe { AXUIElementSetMessagingTimeout(app.raw(), AX_TIMEOUT_SECONDS) };
        app
    }

    fn raw(&self) -> AXUIElementRef {
        self.0.as_CFTypeRef()
    }

    fn attr(&self, name: &str) -> Option<CFType> {
        let mut value: CFTypeRef = std::ptr::null();
        // SAFETY: copies a +1 value or fails.
        let status = unsafe {
            AXUIElementCopyAttributeValue(
                self.raw(),
                cf_string(name).as_concrete_TypeRef(),
                &mut value,
            )
        };
        (status == AX_SUCCESS && !value.is_null())
            .then(|| unsafe { CFType::wrap_under_create_rule(value) })
            .filter(|value| !is_ax_error(value))
    }

    /// Several attributes in one round trip; a missing one is `None`.
    fn attrs(&self, names: &[&str]) -> Vec<Option<CFType>> {
        let keys: Vec<CFString> = names.iter().map(|n| cf_string(n)).collect();
        let keys = CFArray::from_CFTypes(&keys);
        let mut values: CFArrayRef = std::ptr::null();
        // SAFETY: copies a +1 array or fails.
        let status = unsafe {
            AXUIElementCopyMultipleAttributeValues(
                self.raw(),
                keys.as_concrete_TypeRef(),
                0,
                &mut values,
            )
        };
        if status != AX_SUCCESS || values.is_null() {
            return vec![None; names.len()];
        }
        // SAFETY: an owned CFArray of CF values.
        let values: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(values) };
        (0..names.len())
            .map(|i| {
                values
                    .get(i as isize)
                    .map(|v| v.clone())
                    .filter(|v| !is_ax_error(v) && !is_null(v))
            })
            .collect()
    }

    fn string(&self, name: &str) -> Option<String> {
        self.attr(name).and_then(|v| as_string(&v))
    }

    fn element(&self, name: &str) -> Option<Element> {
        self.attr(name).and_then(as_element)
    }

    fn elements(&self, name: &str) -> Vec<Element> {
        self.attr(name).map(as_elements).unwrap_or_default()
    }

    fn actions(&self) -> Vec<String> {
        let mut names: CFArrayRef = std::ptr::null();
        // SAFETY: copies a +1 array or fails.
        let status = unsafe { AXUIElementCopyActionNames(self.raw(), &mut names) };
        if status != AX_SUCCESS || names.is_null() {
            return Vec::new();
        }
        // SAFETY: an owned CFArray of CFStrings.
        let names: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(names) };
        names.iter().filter_map(|n| as_string(&n)).collect()
    }

    fn perform(&self, action: &str) -> Result<(), AXError> {
        // SAFETY: a valid element and action name.
        match unsafe {
            AXUIElementPerformAction(self.raw(), cf_string(action).as_concrete_TypeRef())
        } {
            AX_SUCCESS => Ok(()),
            status => Err(status),
        }
    }

    fn set(&self, name: &str, value: &CFType) -> Result<(), AXError> {
        // SAFETY: a valid element, attribute and value.
        match unsafe {
            AXUIElementSetAttributeValue(
                self.raw(),
                cf_string(name).as_concrete_TypeRef(),
                value.as_CFTypeRef(),
            )
        } {
            AX_SUCCESS => Ok(()),
            status => Err(status),
        }
    }

    fn frame(&self) -> Option<CGRect> {
        let values = self.attrs(&["AXPosition", "AXSize"]);
        rect(values[0].as_ref()?, values[1].as_ref()?)
    }

    fn role(&self) -> String {
        self.string("AXRole").unwrap_or_default()
    }

    /// A short description for notes: role and label.
    fn describe(&self) -> String {
        let role = short_role(&self.role(), self.string("AXSubrole").as_deref());
        let label = self
            .string("AXTitle")
            .filter(|t| !t.is_empty())
            .or_else(|| self.string("AXDescription").filter(|t| !t.is_empty()));
        match label {
            Some(label) => format!("{role} \"{label}\""),
            None => role,
        }
    }
}

fn is_ax_error(value: &CFType) -> bool {
    // SAFETY: type queries on a valid CF object.
    unsafe {
        value.type_of() == AXValueGetTypeID() && AXValueGetType(value.as_CFTypeRef()) == AX_ERROR
    }
}

fn is_null(value: &CFType) -> bool {
    // SAFETY: a plain type-id query.
    value.type_of() == unsafe { CFNullGetTypeID() }
}

/// Without the invisible direction marks some apps wrap text in.
fn as_string(value: &CFType) -> Option<String> {
    value.downcast::<CFString>().map(|s| {
        s.to_string()
            .chars()
            .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'))
            .collect()
    })
}

fn as_element(value: CFType) -> Option<Element> {
    // SAFETY: a type query.
    (value.type_of() == unsafe { AXUIElementGetTypeID() }).then_some(Element(value))
}

fn as_elements(value: CFType) -> Vec<Element> {
    value
        .downcast::<CFArray>()
        .map(|array| {
            array
                .iter()
                // SAFETY: arrays of AX attributes hold CF objects.
                .map(|item| unsafe { CFType::wrap_under_get_rule(*item as CFTypeRef) })
                .filter_map(as_element)
                .collect()
        })
        .unwrap_or_default()
}

fn ax_value<T: Default>(value: &CFType, kind: u32) -> Option<T> {
    // SAFETY: AXValueGetValue writes a `T` of the requested kind.
    unsafe {
        if value.type_of() != AXValueGetTypeID() || AXValueGetType(value.as_CFTypeRef()) != kind {
            return None;
        }
        let mut out = T::default();
        AXValueGetValue(
            value.as_CFTypeRef(),
            kind,
            (&mut out as *mut T).cast::<c_void>(),
        )
        .then_some(out)
    }
}

#[derive(Default, Clone, Copy)]
#[repr(C)]
struct Point {
    x: f64,
    y: f64,
}

#[derive(Default, Clone, Copy)]
#[repr(C)]
struct Size {
    width: f64,
    height: f64,
}

fn rect(position: &CFType, size: &CFType) -> Option<CGRect> {
    let origin: Point = ax_value(position, AX_POINT)?;
    let size: Size = ax_value(size, AX_SIZE)?;
    Some(CGRect::new(
        &CGPoint::new(origin.x, origin.y),
        &CGSize::new(size.width, size.height),
    ))
}

fn intersects(a: &CGRect, b: &CGRect) -> bool {
    a.origin.x < b.origin.x + b.size.width
        && b.origin.x < a.origin.x + a.size.width
        && a.origin.y < b.origin.y + b.size.height
        && b.origin.y < a.origin.y + a.size.height
}

/// `AXButton` → `button`; meaningful subroles replace the role.
fn short_role(role: &str, subrole: Option<&str>) -> String {
    let name = match subrole {
        Some(
            sub @ ("AXSearchField" | "AXSecureTextField" | "AXCloseButton" | "AXMinimizeButton"
            | "AXZoomButton" | "AXFullScreenButton" | "AXToggle" | "AXSwitch"
            | "AXTabButton"),
        ) => sub,
        _ => role,
    };
    let name = name.strip_prefix("AX").unwrap_or(name);
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => "unknown".into(),
    }
}

/// A secondary action's short name: `AXShowMenu` → `showMenu`; a custom
/// action (`Name:Delete\nTarget:…`) → its name.
fn action_name(raw: &str) -> String {
    if let Some(name) = raw.strip_prefix("Name:") {
        return name.lines().next().unwrap_or(name).to_string();
    }
    short_role(raw, None)
}

/// Actions a click already covers, or that mean nothing to an agent.
const HIDDEN_ACTIONS: &[&str] = &["AXPress", "AXScrollToVisible", "AXShowDefaultUI", "AXRaise"];

/// Roles listed even without a label.
const LISTED_ROLES: &[&str] = &[
    "AXButton",
    "AXCheckBox",
    "AXRadioButton",
    "AXPopUpButton",
    "AXMenuButton",
    "AXComboBox",
    "AXTextField",
    "AXTextArea",
    "AXSlider",
    "AXIncrementor",
    "AXLink",
    "AXMenuItem",
    "AXMenuBarItem",
    "AXTab",
    "AXRow",
    "AXCell",
    "AXDisclosureTriangle",
    "AXColorWell",
    "AXDateField",
    "AXWebArea",
    "AXSheet",
    "AXWindow",
    "AXTable",
    "AXOutline",
    "AXList",
];

/// Roles whose value is noise (the scroll position of a scroll area).
const VALUELESS_ROLES: &[&str] = &["AXScrollArea", "AXScrollBar", "AXSplitter", "AXWindow"];

const ATTRS: &[&str] = &[
    "AXRole",
    "AXSubrole",
    "AXTitle",
    "AXDescription",
    "AXValue",
    "AXEnabled",
    "AXFocused",
    "AXSelected",
    "AXChildren",
    "AXPosition",
    "AXSize",
    "AXPlaceholderValue",
];

fn value_text(value: &CFType) -> Option<String> {
    if let Some(s) = as_string(value) {
        return Some(s);
    }
    if let Some(n) = value.downcast::<CFNumber>() {
        if let Some(i) = n.to_i64()
            && n.to_f64().is_none_or(|f| f == i as f64)
        {
            return Some(i.to_string());
        }
        return n.to_f64().map(|f| format!("{f:.3}"));
    }
    if let Some(b) = value.downcast::<CFBoolean>() {
        return Some(bool::from(b).to_string());
    }
    None
}

fn flag(value: Option<&CFType>) -> Option<bool> {
    let value = value?;
    value.downcast::<CFBoolean>().map(bool::from).or_else(|| {
        value
            .downcast::<CFNumber>()
            .and_then(|n| n.to_i64())
            .map(|n| n != 0)
    })
}

struct Walk {
    nodes: Vec<Node>,
    elements: Vec<Handle>,
    omitted: usize,
    /// Elements wholly outside it are scrolled out of view: not listed.
    visible: Option<CGRect>,
    deadline: Instant,
}

impl Walk {
    fn full(&mut self) -> bool {
        self.nodes.len() >= MAX_NODES || Instant::now() >= self.deadline
    }

    fn push(&mut self, node: Node, element: &Element) {
        self.nodes.push(node);
        self.elements.push(Arc::new(element.clone()));
    }

    fn visit(&mut self, element: &Element, depth: usize, in_menu: bool) {
        if self.full() {
            self.omitted += 1;
            return;
        }
        if depth > MAX_DEPTH {
            return;
        }
        let values = element.attrs(ATTRS);
        let get = |i: usize| values[i].as_ref();
        let role = get(0).and_then(as_string).unwrap_or_default();
        let subrole = get(1).and_then(as_string);
        if !in_menu
            && let (Some(visible), Some(frame)) = (
                self.visible,
                get(9).zip(get(10)).and_then(|(p, s)| rect(p, s)),
            )
            && frame.size.width > 0.0
            && frame.size.height > 0.0
            && !intersects(&frame, &visible)
        {
            return;
        }
        let label = [get(2), get(3)]
            .into_iter()
            .flatten()
            .filter_map(as_string)
            .map(|s| s.trim().to_string())
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        let secure = subrole.as_deref() == Some("AXSecureTextField");
        let value = if secure || VALUELESS_ROLES.contains(&role.as_str()) {
            None
        } else {
            get(4).and_then(value_text).or_else(|| {
                get(11)
                    .and_then(as_string)
                    .map(|p| format!("placeholder: {p}"))
            })
        };
        let quiet = matches!(role.as_str(), "AXStaticText" | "AXImage" | "AXGroup" | "")
            && label.is_empty()
            && value.as_deref().is_none_or(str::is_empty);
        let raw_actions = if matches!(role.as_str(), "AXStaticText") {
            Vec::new()
        } else {
            element.actions()
        };
        let pressable = raw_actions.iter().any(|a| a == "AXPress");
        let listed = LISTED_ROLES.contains(&role.as_str())
            || !label.is_empty()
            || value.as_deref().is_some_and(|v| !v.is_empty())
            || pressable;
        let children_depth = if listed && (pressable || !quiet) {
            self.push(
                Node {
                    depth,
                    role: short_role(&role, subrole.as_deref()),
                    label,
                    value,
                    enabled: flag(get(5)).unwrap_or(true),
                    focused: flag(get(6)).unwrap_or(false),
                    selected: flag(get(7)).unwrap_or(false),
                    secure,
                    actions: raw_actions
                        .iter()
                        .filter(|a| !HIDDEN_ACTIONS.contains(&a.as_str()))
                        .map(|a| action_name(a))
                        .collect(),
                },
                element,
            );
            depth + 1
        } else {
            depth
        };
        // A menu bar item's menu is listed only when the agent opened it.
        if role == "AXMenuBarItem" {
            return;
        }
        for child in get(8).cloned().map(as_elements).unwrap_or_default() {
            self.visit(&child, children_depth, in_menu || role == "AXMenu");
        }
    }
}

/// The window an agent works in: focused, else main, else the first.
fn main_window(app: &Element) -> Option<Element> {
    app.element("AXFocusedWindow")
        .or_else(|| app.element("AXMainWindow"))
        .or_else(|| app.elements("AXWindows").into_iter().next())
}

/// `_AXUIElementGetWindow`: the CGWindowID behind a window element. Private
/// but long-standing; looked up at run time.
fn window_id(window: &Element, pid: i32, frame: Option<CGRect>) -> Option<u32> {
    type GetWindow = unsafe extern "C" fn(AXUIElementRef, *mut u32) -> AXError;
    static GET: OnceLock<Option<GetWindow>> = OnceLock::new();
    let get = GET.get_or_init(|| {
        // SAFETY: a symbol lookup in the loaded HIServices image.
        let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"_AXUIElementGetWindow".as_ptr()) };
        // SAFETY: the function has this signature.
        (!symbol.is_null())
            .then(|| unsafe { std::mem::transmute::<*mut c_void, GetWindow>(symbol) })
    });
    if let Some(get) = get {
        let mut id = 0u32;
        // SAFETY: a valid window element and out pointer.
        if unsafe { get(window.raw(), &mut id) } == AX_SUCCESS && id != 0 {
            return Some(id);
        }
    }
    // Otherwise the app's window with the same bounds.
    let frame = frame?;
    let windows = copy_window_info(
        kCGWindowListOptionAll | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    )?;
    windows.iter().find_map(|item| {
        // SAFETY: window-info dictionaries.
        let item = unsafe { CFType::wrap_under_get_rule(*item as CFTypeRef) };
        let dict = item.downcast::<CFDictionary>()?;
        // SAFETY: the key statics are CFString constants.
        unsafe {
            let owner = dictionary_number(&dict, kCGWindowOwnerPID)?.to_i32()?;
            let bounds = dictionary_value(&dict, kCGWindowBounds)?
                .downcast::<CFDictionary>()
                .and_then(|b| CGRect::from_dict_representation(&b))?;
            let same = (bounds.origin.x - frame.origin.x).abs() <= 2.0
                && (bounds.origin.y - frame.origin.y).abs() <= 2.0
                && (bounds.size.width - frame.size.width).abs() <= 2.0
                && (bounds.size.height - frame.size.height).abs() <= 2.0;
            (owner == pid && same)
                .then(|| dictionary_number(&dict, kCGWindowNumber)?.to_i64())
                .flatten()
                .map(|n| n as u32)
        }
    })
}

/// The window a snapshot showed, for mapping image points back to it.
struct WindowInfo {
    id: Option<u32>,
    frame: CGRect,
    size: (usize, usize),
    minimized: bool,
}

fn capture_window(info: &WindowInfo) -> Result<Rgba, String> {
    if info.minimized {
        return Err("the window is minimized".into());
    }
    let id = info
        .id
        .ok_or_else(|| "the window could not be identified".to_string())?;
    let image = capture_kit::window(id, info.size.0, info.size.1).map_err(|error| {
        if error.downcast_ref::<MissingPermission>().is_some() {
            "Screen Recording is not allowed".to_string()
        } else {
            format!("{error:#}")
        }
    })?;
    image_rgba(&image).map_err(|e| format!("{e:#}"))
}

/// Running apps with a normal window, by pid.
fn windowed_pids() -> Vec<(i32, usize)> {
    let mut counts: Vec<(i32, usize)> = Vec::new();
    let Some(windows) = copy_window_info(
        kCGWindowListOptionAll | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    ) else {
        return counts;
    };
    for item in windows.iter() {
        // SAFETY: window-info dictionaries.
        let item = unsafe { CFType::wrap_under_get_rule(*item as CFTypeRef) };
        let Some(dict) = item.downcast::<CFDictionary>() else {
            continue;
        };
        // SAFETY: the key statics are CFString constants.
        let (layer, alpha, pid, bounds) = unsafe {
            (
                dictionary_number(&dict, kCGWindowLayer).and_then(|n| n.to_i64()),
                dictionary_number(&dict, kCGWindowAlpha).and_then(|n| n.to_f64()),
                dictionary_number(&dict, kCGWindowOwnerPID).and_then(|n| n.to_i32()),
                dictionary_value(&dict, kCGWindowBounds)
                    .and_then(|v| v.downcast::<CFDictionary>())
                    .and_then(|b| CGRect::from_dict_representation(&b)),
            )
        };
        let (Some(0), Some(pid), Some(bounds)) = (layer, pid, bounds) else {
            continue;
        };
        if alpha.is_some_and(|a| a <= 0.0) || bounds.size.width < 40.0 || bounds.size.height < 40.0
        {
            continue;
        }
        match counts.iter_mut().find(|(p, _)| *p == pid) {
            Some((_, n)) => *n += 1,
            None => counts.push((pid, 1)),
        }
    }
    counts
}

fn bundle_target(path: &Path) -> Option<TargetApp> {
    let bundle = CFBundle::new(CFURL::from_path(path, true)?)?;
    let bundle_id = bundle_string(&bundle, "CFBundleIdentifier");
    let name = bundle_string(&bundle, "CFBundleDisplayName")
        .or_else(|| bundle_string(&bundle, "CFBundleName"))
        .or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()))?;
    Some(TargetApp {
        own: bundle_id
            .as_deref()
            .is_some_and(|id| id.starts_with("dev.halterio.")),
        name,
        id: bundle_id,
    })
}

/// An installed app by bundle id or by name.
fn installed(query: &str) -> Option<PathBuf> {
    let name = query.trim().trim_end_matches(".app");
    let mut dirs: Vec<PathBuf> = APP_DIRS.iter().map(PathBuf::from).collect();
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join("Applications"));
    }
    for dir in &dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
            let is_app = path.extension().is_some_and(|e| e == "app");
            if !is_app {
                continue;
            }
            if stem
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
            {
                return Some(path);
            }
            if name.contains('.')
                && bundle_target(&path)
                    .and_then(|t| t.id)
                    .is_some_and(|id| id.eq_ignore_ascii_case(name))
            {
                return Some(path);
            }
        }
    }
    None
}

fn matches(app: &TargetApp, query: &str) -> bool {
    let query = query.trim().trim_end_matches(".app");
    app.name.eq_ignore_ascii_case(query)
        || app
            .id
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case(query))
}

pub struct MacApps {
    /// Apps already asked to expose their full tree (Electron, Chromium).
    exposed: Mutex<HashSet<i32>>,
}

impl MacApps {
    pub fn new() -> Self {
        MacApps {
            exposed: Mutex::new(HashSet::new()),
        }
    }

    fn app_element(&self, pid: i32) -> anyhow::Result<Element> {
        if !accessibility_granted() {
            return Err(MissingPermission(PermissionKind::Accessibility).into());
        }
        let app = Element::application(pid);
        if self.exposed.lock().unwrap().insert(pid) {
            // Electron and Chromium build their accessibility tree only when
            // asked; other apps ignore the attribute.
            let _ = app.set(
                "AXManualAccessibility",
                &CFBoolean::true_value().as_CFType(),
            );
        }
        Ok(app)
    }
}

fn element(handle: &Handle) -> anyhow::Result<&Element> {
    handle
        .downcast_ref::<Element>()
        .context("not an accessibility element")
}

fn ax_failed(what: &str, status: AXError) -> anyhow::Error {
    anyhow!("{what} failed (accessibility error {status})")
}

/// The nearest element at or above `start` (up to `levels` parents) that
/// offers `action`.
fn with_action(start: &Element, action: &str, levels: usize) -> Option<Element> {
    let mut current = Some(start.clone());
    for _ in 0..=levels {
        let element = current?;
        if element.actions().iter().any(|a| a == action) {
            return Some(element);
        }
        current = element.element("AXParent");
    }
    None
}

fn post_key(pid: i32, code: u16, flags: CGEventFlags, text: Option<&[u16]>) -> anyhow::Result<()> {
    for down in [true, false] {
        let event = CGEvent::new_keyboard_event(source()?, code, down).map_err(event_error)?;
        event.set_flags(flags);
        if let Some(text) = text {
            event.set_string_from_utf16_unchecked(text);
        }
        event.post_to_pid(pid);
        std::thread::sleep(Duration::from_millis(4));
    }
    Ok(())
}

fn chord_flags(modifiers: &[Modifier]) -> CGEventFlags {
    modifiers
        .iter()
        .fold(CGEventFlags::CGEventFlagNull, |flags, m| {
            flags | modifier_key(*m).1
        })
}

/// The menu item whose shortcut is `chord`, searched in the menu bar.
fn menu_item_for(app: &Element, chord: &Chord) -> Option<(Element, String)> {
    let Key::Char(c) = chord.key else {
        return None;
    };
    // AXMenuItemCmdModifiers: bit 0 Shift, 1 Option, 2 Control, 3 no Command.
    let wanted = {
        let has = |m: Modifier| chord.modifiers.contains(&m);
        let mut bits = 0i64;
        if has(Modifier::Shift) || c.is_ascii_uppercase() {
            bits |= 1;
        }
        if has(Modifier::Alt) {
            bits |= 2;
        }
        if has(Modifier::Ctrl) {
            bits |= 4;
        }
        if !has(Modifier::Win) {
            bits |= 8;
        }
        bits
    };
    let bar = app.element("AXMenuBar")?;
    let mut budget = 3_000usize;
    fn search(
        element: &Element,
        path: &mut Vec<String>,
        c: char,
        wanted: i64,
        budget: &mut usize,
    ) -> Option<(Element, String)> {
        for child in element.elements("AXChildren") {
            if *budget == 0 {
                return None;
            }
            *budget -= 1;
            let values = child.attrs(&[
                "AXRole",
                "AXTitle",
                "AXMenuItemCmdChar",
                "AXMenuItemCmdModifiers",
            ]);
            let role = values[0].as_ref().and_then(as_string).unwrap_or_default();
            let title = values[1].as_ref().and_then(as_string).unwrap_or_default();
            if role == "AXMenuItem"
                && let Some(key) = values[2].as_ref().and_then(as_string)
                && key.chars().count() == 1
                && key.to_lowercase() == c.to_lowercase().to_string()
            {
                let mods = values[3]
                    .as_ref()
                    .and_then(|v| v.downcast::<CFNumber>())
                    .and_then(|n| n.to_i64())
                    .unwrap_or(0);
                if mods == wanted {
                    path.push(title);
                    return Some((child, path.join(" › ")));
                }
            }
            path.push(title);
            if let Some(found) = search(&child, path, c, wanted, budget) {
                return Some(found);
            }
            path.pop();
        }
        None
    }
    search(&bar, &mut Vec::new(), c, wanted, &mut budget).map(|(item, path)| {
        let path = path
            .split(" › ")
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" › ");
        (item, path)
    })
}

impl AppDesktop for MacApps {
    fn list(&self) -> anyhow::Result<Vec<AppSummary>> {
        let active = focused_pid();
        let mut apps: Vec<AppSummary> = windowed_pids()
            .into_iter()
            .map(|(pid, windows)| AppSummary {
                app: AppRef {
                    target: app_for_pid(pid),
                    pid,
                },
                windows,
                active: Some(pid) == active,
                hidden: false,
            })
            .collect();
        apps.sort_by(|a, b| {
            b.active.cmp(&a.active).then_with(|| {
                a.app
                    .target
                    .name
                    .to_lowercase()
                    .cmp(&b.app.target.name.to_lowercase())
            })
        });
        Ok(apps)
    }

    fn open(&self, query: &str, allow: &dyn Fn(&TargetApp) -> bool) -> anyhow::Result<AppRef> {
        let running = |query: &str| {
            windowed_pids()
                .into_iter()
                .map(|(pid, _)| AppRef {
                    target: app_for_pid(pid),
                    pid,
                })
                .find(|app| matches(&app.target, query))
        };
        if let Some(app) = running(query) {
            return Ok(app);
        }
        let path = installed(query).with_context(|| {
            format!("No running app or installed app is called \"{query}\". Use list_apps.")
        })?;
        let target = bundle_target(&path).context("not an app bundle")?;
        if !allow(&target) {
            // The caller refuses it by name; nothing is launched.
            return Ok(AppRef { target, pid: 0 });
        }
        // `open -g` launches (or reopens) the app without bringing it forward.
        let status = std::process::Command::new("/usr/bin/open")
            .arg("-g")
            .arg(&path)
            .status()
            .context("could not run open")?;
        if !status.success() {
            bail!("macOS could not open {}", target.name);
        }
        let started = Instant::now();
        while started.elapsed() < LAUNCH_TIMEOUT {
            std::thread::sleep(Duration::from_millis(250));
            let launched = windowed_pids().into_iter().find(|(pid, _)| {
                executable(*pid)
                    .as_deref()
                    .and_then(app_bundle)
                    .is_some_and(|bundle| bundle == path)
            });
            if let Some((pid, _)) = launched {
                // Give the first window a moment to fill in.
                std::thread::sleep(Duration::from_millis(500));
                return Ok(AppRef {
                    target: app_for_pid(pid),
                    pid,
                });
            }
        }
        bail!(
            "{} was opened but showed no window within {} seconds",
            target.name,
            LAUNCH_TIMEOUT.as_secs()
        )
    }

    fn snapshot(&self, app: &AppRef, expanded: Option<&str>) -> anyhow::Result<Snapshot> {
        let root = self.app_element(app.pid)?;
        let window = main_window(&root);
        let mut walk = Walk {
            nodes: Vec::new(),
            elements: Vec::new(),
            omitted: 0,
            visible: None,
            deadline: Instant::now() + WALK_BUDGET,
        };
        let mut info = None;
        let mut title = None;
        if let Some(window) = &window {
            let frame = window.frame();
            walk.visible = frame;
            title = window.string("AXTitle").filter(|t| !t.is_empty());
            let minimized = flag(window.attr("AXMinimized").as_ref()).unwrap_or(false);
            if let Some(frame) = frame {
                let scale = backing_scale();
                let mut width = frame.size.width * scale;
                let mut height = frame.size.height * scale;
                let longest = width.max(height);
                if longest > MAX_IMAGE_SIDE {
                    width *= MAX_IMAGE_SIDE / longest;
                    height *= MAX_IMAGE_SIDE / longest;
                }
                info = Some(WindowInfo {
                    id: window_id(window, app.pid, Some(frame)),
                    frame,
                    size: (
                        width.round().max(1.0) as usize,
                        height.round().max(1.0) as usize,
                    ),
                    minimized,
                });
            }
            walk.visit(window, 0, false);
        }
        // Context menus and pop-ups the app has open.
        for child in root.elements("AXChildren") {
            if child.role() == "AXMenu" {
                walk.visit(&child, 0, true);
            }
        }
        if let Some(bar) = root.element("AXMenuBar") {
            for item in bar.elements("AXChildren") {
                let title = item.string("AXTitle").unwrap_or_default();
                // The Apple menu is the system's, not the app's.
                if title.is_empty() || title == "Apple" {
                    continue;
                }
                walk.push(
                    Node {
                        depth: 0,
                        role: "menuBarItem".into(),
                        label: title.clone(),
                        enabled: true,
                        ..Node::default()
                    },
                    &item,
                );
                if expanded == Some(title.as_str()) {
                    for menu in item.elements("AXChildren") {
                        walk.visit(&menu, 1, true);
                    }
                }
            }
        }
        if window.is_none() && walk.nodes.is_empty() {
            bail!(
                "{} has no window and no menu bar to work with",
                app.target.name
            );
        }
        let pixels = match &info {
            Some(info) => capture_window(info),
            None => Err(format!(
                "{} has no open window (press_key cmd+n, or a File menu item, may open one)",
                app.target.name
            )),
        };
        Ok(Snapshot {
            window_title: title,
            nodes: walk.nodes,
            elements: walk.elements,
            omitted: walk.omitted,
            pixels,
            window: info.map(|info| Arc::new(info) as Handle),
        })
    }

    fn capture(&self, _app: &AppRef, snapshot: &Snapshot) -> Option<Rgba> {
        let info = snapshot.window.as_ref()?.downcast_ref::<WindowInfo>()?;
        capture_window(info).ok()
    }

    fn hit(&self, app: &AppRef, snapshot: &Snapshot, fx: f64, fy: f64) -> anyhow::Result<Handle> {
        let info = snapshot
            .window
            .as_ref()
            .and_then(|w| w.downcast_ref::<WindowInfo>())
            .context("this state has no window")?;
        let x = info.frame.origin.x + fx * info.frame.size.width;
        let y = info.frame.origin.y + fy * info.frame.size.height;
        let root = self.app_element(app.pid)?;
        let mut raw: AXUIElementRef = std::ptr::null();
        // SAFETY: copies a +1 element or fails.
        let status =
            unsafe { AXUIElementCopyElementAtPosition(root.raw(), x as f32, y as f32, &mut raw) };
        if status != AX_SUCCESS {
            return Err(Foreground(format!(
                "no accessibility element is at that point (accessibility error {status})"
            ))
            .into());
        }
        // SAFETY: an owned element.
        let element = unsafe { Element::from_create(raw) }
            .context("no accessibility element at that point")?;
        Ok(Arc::new(element))
    }

    fn perform(&self, app: &AppRef, step: Step<'_>) -> anyhow::Result<Performed> {
        let root = self.app_element(app.pid)?;
        let done = |how: String| {
            Ok(Performed {
                how,
                expand_menu: None,
            })
        };
        match step {
            Step::Click {
                element: handle,
                button,
                clicks,
            } => {
                let target = element(handle)?;
                let role = target.role();
                match (button, clicks) {
                    (MouseButton::Left, 1) => {
                        if role == "AXMenuBarItem" {
                            let title = target.string("AXTitle").unwrap_or_default();
                            return Ok(Performed {
                                how: format!(
                                    "Listed the {title} menu's items without opening it on \
                                     screen; click one to choose it"
                                ),
                                expand_menu: Some(title),
                            });
                        }
                        if matches!(
                            role.as_str(),
                            "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField"
                        ) {
                            target
                                .set("AXFocused", &CFBoolean::true_value().as_CFType())
                                .map_err(|s| ax_failed("Focusing the field", s))?;
                            return done(format!("Focused {}", target.describe()));
                        }
                        if let Some(pressable) = with_action(target, "AXPress", 3) {
                            pressable
                                .perform("AXPress")
                                .map_err(|s| ax_failed("Pressing", s))?;
                            return done(format!("Pressed {}", pressable.describe()));
                        }
                        if matches!(role.as_str(), "AXRow" | "AXCell" | "AXOutlineRow")
                            || target.attr("AXSelected").is_some()
                        {
                            let row = if role == "AXCell" {
                                target.element("AXParent").unwrap_or_else(|| target.clone())
                            } else {
                                target.clone()
                            };
                            row.set("AXSelected", &CFBoolean::true_value().as_CFType())
                                .map_err(|s| ax_failed("Selecting", s))?;
                            return done(format!("Selected {}", row.describe()));
                        }
                        Err(Foreground(format!(
                            "{} has no accessibility action for a click",
                            target.describe()
                        ))
                        .into())
                    }
                    (MouseButton::Left, _) => match with_action(target, "AXOpen", 3) {
                        Some(openable) => {
                            openable
                                .perform("AXOpen")
                                .map_err(|s| ax_failed("Opening", s))?;
                            done(format!("Opened {}", openable.describe()))
                        }
                        None => Err(Foreground(format!(
                            "a double-click on {} has no accessibility equivalent",
                            target.describe()
                        ))
                        .into()),
                    },
                    (MouseButton::Right, _) => match with_action(target, "AXShowMenu", 2) {
                        Some(menu) => {
                            menu.perform("AXShowMenu")
                                .map_err(|s| ax_failed("Opening the context menu", s))?;
                            done(format!("Opened the context menu of {}", menu.describe()))
                        }
                        None => Err(Foreground(format!(
                            "{} has no context menu action",
                            target.describe()
                        ))
                        .into()),
                    },
                    (MouseButton::Middle, _) => Err(Foreground(
                        "a middle click has no accessibility equivalent".into(),
                    )
                    .into()),
                }
            }
            Step::Secondary {
                element: handle,
                action,
            } => {
                let target = element(handle)?;
                let actions = target.actions();
                let wanted = action.trim();
                let found = actions.iter().find(|raw| {
                    raw.as_str() == wanted
                        || action_name(raw).eq_ignore_ascii_case(wanted)
                        || raw
                            .strip_prefix("AX")
                            .is_some_and(|a| a.eq_ignore_ascii_case(wanted))
                });
                let Some(raw) = found else {
                    let listed: Vec<String> = actions
                        .iter()
                        .filter(|a| !HIDDEN_ACTIONS.contains(&a.as_str()))
                        .map(|a| action_name(a))
                        .collect();
                    bail!(
                        "{} has no action \"{wanted}\"; it offers: {}",
                        target.describe(),
                        if listed.is_empty() {
                            "none".into()
                        } else {
                            listed.join(", ")
                        }
                    );
                };
                target
                    .perform(raw)
                    .map_err(|s| ax_failed(&format!("The {} action", action_name(raw)), s))?;
                done(format!(
                    "Performed {} on {}",
                    action_name(raw),
                    target.describe()
                ))
            }
            Step::SetValue {
                element: handle,
                value,
            } => {
                let target = element(handle)?;
                if target.string("AXSubrole").as_deref() == Some("AXSecureTextField") {
                    return Err(SecureField.into());
                }
                // Match the control's own type: sliders and steppers take
                // numbers, checkboxes booleans-as-numbers.
                let current = target.attr("AXValue");
                let new: CFType = match current.as_ref() {
                    Some(v) if v.downcast::<CFNumber>().is_some() => {
                        let number: f64 = match value.trim() {
                            "true" | "on" => 1.0,
                            "false" | "off" => 0.0,
                            other => other.parse().with_context(|| {
                                format!("{} takes a number, not \"{value}\"", target.describe())
                            })?,
                        };
                        CFNumber::from(number).as_CFType()
                    }
                    Some(v) if v.downcast::<CFBoolean>().is_some() => {
                        CFBoolean::from(matches!(value.trim(), "true" | "on" | "1")).as_CFType()
                    }
                    _ => CFString::new(value).as_CFType(),
                };
                target
                    .set("AXValue", &new)
                    .map_err(|s| ax_failed(&format!("Setting {}", target.describe()), s))?;
                done(format!("Set {}", target.describe()))
            }
            Step::Type { text } => {
                let focused = root.element("AXFocusedUIElement");
                if let Some(focused) = &focused
                    && focused.string("AXSubrole").as_deref() == Some("AXSecureTextField")
                {
                    return Err(SecureField.into());
                }
                let mut chars = text.chars().peekable();
                while let Some(c) = chars.next() {
                    match c {
                        '\r' | '\n' => {
                            if c == '\r' && chars.peek() == Some(&'\n') {
                                chars.next();
                            }
                            post_key(app.pid, 0x24, CGEventFlags::CGEventFlagNull, None)?;
                        }
                        '\t' => post_key(app.pid, 0x30, CGEventFlags::CGEventFlagNull, None)?,
                        c => post_key(app.pid, 0, CGEventFlags::CGEventFlagNull, Some(&utf16(c)))?,
                    }
                }
                done(match focused {
                    Some(focused) => format!("Typed into {}", focused.describe()),
                    None => "Typed, but the app reports no focused field; click a field first if \
                             nothing appeared"
                        .into(),
                })
            }
            Step::Key { chord } => {
                let shortcut = chord
                    .modifiers
                    .iter()
                    .any(|m| matches!(m, Modifier::Win | Modifier::Ctrl));
                if shortcut && let Some((item, path)) = menu_item_for(&root, chord) {
                    if !flag(item.attr("AXEnabled").as_ref()).unwrap_or(true) {
                        bail!("{} ({}) is disabled right now", path, chord.label);
                    }
                    item.perform("AXPress")
                        .map_err(|s| ax_failed(&format!("Choosing {path}"), s))?;
                    return done(format!(
                        "Chose {path}, the menu item for {}. Commands that act on a selection \
                         can do nothing while the app is in the background; if so, use \
                         set_value or the whole-screen tools",
                        chord.label
                    ));
                }
                let flags = chord_flags(&chord.modifiers);
                let (code, extra, text) = match chord.key {
                    Key::Named(named) => {
                        let (code, extra) = named_key(named)?;
                        (code, extra, None)
                    }
                    Key::Char(c) => {
                        let (code, shift) = character_key(c).with_context(|| {
                            format!("`{c}` has no key on a US keyboard; use type_text")
                        })?;
                        let extra = if shift {
                            CGEventFlags::CGEventFlagShift
                        } else {
                            CGEventFlags::CGEventFlagNull
                        };
                        (code, extra, (!shortcut).then(|| utf16(c)))
                    }
                    Key::Modifier(_) => {
                        bail!("press_key needs a key, not only a modifier");
                    }
                };
                post_key(app.pid, code, flags | extra, text.as_deref())?;
                done(if shortcut {
                    format!(
                        "Sent {} to the app; no menu item owns it, and macOS may ignore \
                         shortcuts for an app in the background",
                        chord.label
                    )
                } else {
                    format!("Pressed {}", chord.label)
                })
            }
            Step::Scroll {
                element: handle,
                direction,
                amount,
            } => {
                let target = element(handle)?;
                let mut current = Some(target.clone());
                let mut area = None;
                for _ in 0..10 {
                    let Some(element) = current else { break };
                    if element.role() == "AXScrollArea" {
                        area = Some(element);
                        break;
                    }
                    current = element.element("AXParent");
                }
                let area = area.ok_or_else(|| {
                    Foreground(format!(
                        "{} is not inside a scrollable area",
                        target.describe()
                    ))
                })?;
                let vertical = matches!(direction, ScrollDirection::Up | ScrollDirection::Down);
                let bar = area
                    .element(if vertical {
                        "AXVerticalScrollBar"
                    } else {
                        "AXHorizontalScrollBar"
                    })
                    .ok_or_else(|| {
                        Foreground(format!(
                            "the area around {} cannot scroll {}",
                            target.describe(),
                            if vertical { "vertically" } else { "sideways" }
                        ))
                    })?;
                let position = bar
                    .attr("AXValue")
                    .and_then(|v| v.downcast::<CFNumber>())
                    .and_then(|n| n.to_f64())
                    .unwrap_or(0.0);
                // One step is most of a page: the visible share of the content.
                let page = match (
                    area.frame(),
                    area.elements("AXContents").first().and_then(Element::frame),
                ) {
                    (Some(view), Some(content)) => {
                        let (view, content) = if vertical {
                            (view.size.height, content.size.height)
                        } else {
                            (view.size.width, content.size.width)
                        };
                        if content > view && view > 0.0 {
                            (view / (content - view)) * 0.9
                        } else {
                            1.0
                        }
                    }
                    _ => 0.1,
                };
                let sign = match direction {
                    ScrollDirection::Up | ScrollDirection::Left => -1.0,
                    ScrollDirection::Down | ScrollDirection::Right => 1.0,
                };
                let next = (position + sign * page * amount as f64).clamp(0.0, 1.0);
                bar.set("AXValue", &CFNumber::from(next).as_CFType())
                    .map_err(|s| ax_failed("Scrolling", s))?;
                done(format!(
                    "Scrolled {} from {:.0}% to {:.0}%",
                    format!("{direction:?}").to_lowercase(),
                    position * 100.0,
                    next * 100.0
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_actions_read_short() {
        assert_eq!(short_role("AXButton", None), "button");
        assert_eq!(
            short_role("AXTextField", Some("AXSecureTextField")),
            "secureTextField"
        );
        assert_eq!(short_role("AXButton", Some("AXCloseButton")), "closeButton");
        assert_eq!(short_role("AXGroup", Some("AXUnknown")), "group");
        assert_eq!(action_name("AXShowMenu"), "showMenu");
        assert_eq!(
            action_name("Name:Delete\nTarget:0x0\nSelector:(null)"),
            "Delete"
        );
    }

    /// Opens Calculator in the background and presses buttons by number:
    /// `cargo test -p halterio-engine --lib computer_use::macos_apps -- --ignored --nocapture`
    #[test]
    #[ignore = "drives Calculator"]
    fn live_calculator() {
        let apps = MacApps::new();
        let app = apps.open("Calculator", &|_| true).unwrap();
        let snapshot = apps.snapshot(&app, None).unwrap();
        println!(
            "{}",
            super::super::apps::render_tree(&snapshot.nodes, snapshot.omitted)
        );
        let find = |label: &str| {
            snapshot
                .nodes
                .iter()
                .position(|n| n.role == "button" && n.label == label)
                .unwrap_or_else(|| panic!("no button {label}"))
        };
        for label in ["7", "8"] {
            let done = apps
                .perform(
                    &app,
                    Step::Click {
                        element: &snapshot.elements[find(label)],
                        button: MouseButton::Left,
                        clicks: 1,
                    },
                )
                .unwrap();
            println!("{}", done.how);
        }
        let after = apps.snapshot(&app, None).unwrap();
        let shown: Vec<_> = after
            .nodes
            .iter()
            .filter(|n| n.role == "staticText")
            .filter_map(|n| n.value.clone())
            .collect();
        println!("display: {shown:?}");
        let pixels = after.pixels.as_ref().expect("window image");
        println!("image: {}x{}", pixels.width, pixels.height);
        let png = super::super::pixels::encode_png(pixels).unwrap();
        std::fs::write(std::env::temp_dir().join("halterio-calculator.png"), png).unwrap();
        assert!(shown.iter().any(|v| v.contains('7') && v.contains('8')));
    }
}
