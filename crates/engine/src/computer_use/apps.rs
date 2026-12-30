//! App mode: an agent uses one app's window in the background, the way
//! Codex's Computer Use does, without taking the user's pointer or focus.
//!
//! [`ComputerUse::app_state`] opens the app (launching it in the background
//! if it is not running) and returns its window as a numbered accessibility
//! tree plus an image of just that window, captured even when other windows
//! cover it. [`ComputerUse::app_act`] performs one action on an element of
//! the latest state (by its number, or by a point in the image) through the
//! accessibility API or events sent to the app's process, then returns the
//! new state.
//!
//! The rules of the whole-screen mode apply unchanged: the user's switch,
//! one call at a time, one agent holding Computer Use, no protected apps, no
//! typing into password fields. A step the app cannot take in the background
//! (neither through accessibility nor, on Windows, as pointer input sent to its
//! window) fails with [`ComputerUseError::NeedsForeground`], which points the
//! agent at the whole-screen tools.

use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use base64::Engine as _;
use serde::Deserialize;

use super::action::{Chord, Modifier, MouseButton, ScrollDirection};
use super::geometry::fit;
use super::pixels::{self, Fingerprint};
use super::protected::{self, TargetApp};
use super::{CHANGE_THRESHOLD, ComputerUse, ComputerUseError, FrameKind, Rgba, ViewFrame};

/// The most elements one state lists; the rest is summarized.
pub const MAX_NODES: usize = 1_200;
/// Longest value shown for one element.
const MAX_VALUE_CHARS: usize = 300;

/// A platform element reference (an `AXUIElement` on macOS, a UI Automation
/// element or classic menu item on Windows).
pub type Handle = Arc<dyn Any + Send + Sync>;

/// One element of an app's window as the model reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Node {
    pub depth: usize,
    /// `button`, `textField`, `menuItem`: the platform role without its prefix.
    pub role: String,
    pub label: String,
    pub value: Option<String>,
    pub enabled: bool,
    pub focused: bool,
    pub selected: bool,
    /// A password field: never typed into or read.
    pub secure: bool,
    /// Actions besides a plain click, e.g. `showMenu`, `increment`.
    pub actions: Vec<String>,
}

/// A running (or launchable) app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRef {
    pub target: TargetApp,
    pub pid: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSummary {
    pub app: AppRef,
    pub windows: usize,
    /// The app the user is in.
    pub active: bool,
    /// Its windows are on the agent's hidden desktop.
    pub hidden: bool,
}

/// One look at an app.
pub struct Snapshot {
    pub window_title: Option<String>,
    pub nodes: Vec<Node>,
    /// Parallel to `nodes`.
    pub elements: Vec<Handle>,
    /// Elements past [`MAX_NODES`] that were left out.
    pub omitted: usize,
    /// The window's pixels, or why there are none (minimized, no window).
    pub pixels: Result<Rgba, String>,
    /// Platform data for mapping image points back to the window.
    pub window: Option<Handle>,
}

/// One action with its targets resolved to elements.
pub enum Step<'a> {
    Click {
        element: &'a Handle,
        button: MouseButton,
        clicks: u8,
    },
    Secondary {
        element: &'a Handle,
        action: &'a str,
    },
    SetValue {
        element: &'a Handle,
        value: &'a str,
    },
    Type {
        text: &'a str,
    },
    Key {
        chord: &'a Chord,
    },
    Scroll {
        element: &'a Handle,
        direction: ScrollDirection,
        amount: u32,
    },
}

/// Where pointer input lands in the latest state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    /// The middle of an element, by its number.
    Element(usize),
    /// Fractions of the window image.
    Point { fx: f64, fy: f64 },
}

/// Pointer input for the app's window itself, for what no accessibility
/// action covers.
#[derive(Debug, Clone, PartialEq)]
pub enum Pointer<'a> {
    Click {
        at: Place,
        button: MouseButton,
        clicks: u8,
        modifiers: &'a [Modifier],
    },
    Drag {
        from: Place,
        to: Place,
    },
    Scroll {
        at: Place,
        direction: ScrollDirection,
        amount: u32,
    },
}

/// What the platform did, for the note the agent reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Performed {
    pub how: String,
    /// A menu-bar menu to list in full in the next state.
    pub expand_menu: Option<String>,
}

/// The step cannot happen without the real pointer or keyboard focus.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Foreground(pub String);

/// The text would go into a password field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the focused field is a password field")]
pub struct SecureField;

/// The platform side of app mode.
pub trait AppDesktop: Send + Sync + 'static {
    /// Apps with windows, the user's active app first.
    fn list(&self) -> anyhow::Result<Vec<AppSummary>>;
    /// A running app by name or id (bundle id, executable); otherwise an
    /// installed one, launched in the background once `allow` accepts it.
    fn open(&self, query: &str, allow: &dyn Fn(&TargetApp) -> bool) -> anyhow::Result<AppRef>;
    /// The app's current window; `expanded` names a menu-bar menu to list.
    fn snapshot(&self, app: &AppRef, expanded: Option<&str>) -> anyhow::Result<Snapshot>;
    /// Only the window's pixels, for waiting until it settles.
    fn capture(&self, app: &AppRef, snapshot: &Snapshot) -> Option<Rgba>;
    /// The element under (`fx`, `fy`), fractions of the window image.
    fn hit(&self, app: &AppRef, snapshot: &Snapshot, fx: f64, fy: f64) -> anyhow::Result<Handle>;
    fn perform(&self, app: &AppRef, step: Step<'_>) -> anyhow::Result<Performed>;
    /// Send pointer input to the app's window without the user's pointer.
    /// `None` where the platform has no way to.
    fn pointer(
        &self,
        _app: &AppRef,
        _snapshot: &Snapshot,
        _input: &Pointer<'_>,
    ) -> Option<anyhow::Result<Performed>> {
        None
    }
    /// Whether agents can have a desktop of their own here, out of sight.
    fn has_hidden_desktop(&self) -> bool {
        false
    }
    /// Open apps there from now on. Off closes what is open there, which may
    /// take a few seconds.
    fn set_hidden_desktop(&self, _on: bool) -> anyhow::Result<()> {
        anyhow::bail!("there is no hidden desktop on this platform")
    }
    /// Whether `app` is on the hidden desktop; `None` while that is off.
    fn on_hidden_desktop(&self, _app: &AppRef) -> Option<bool> {
        None
    }
}

/// The latest state of one app, which element numbers refer to.
pub(super) struct AppSession {
    app: AppRef,
    snapshot: Snapshot,
    print: Option<Fingerprint>,
    image: Option<(u32, u32)>,
    expanded: Option<String>,
}

#[derive(Default)]
pub(super) struct AppSessions {
    by_pid: HashMap<i32, AppSession>,
}

impl AppSessions {
    pub(super) fn clear(&mut self) {
        self.by_pid.clear();
    }
}

/// Where a pointer action lands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Element(usize),
    Point { x: f64, y: f64 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum AppAction {
    Click {
        target: Target,
        button: MouseButton,
        clicks: u8,
        modifiers: Vec<Modifier>,
        /// Skip the accessibility action and send the window a pointer click.
        pointer: bool,
    },
    Drag {
        from: Target,
        to: Target,
    },
    Secondary {
        element: usize,
        action: String,
    },
    SetValue {
        element: usize,
        value: String,
    },
    Type {
        text: String,
    },
    Key {
        chord: Chord,
    },
    Scroll {
        target: Target,
        direction: ScrollDirection,
        amount: u32,
    },
}

impl AppAction {
    fn summary(&self, app: &str) -> String {
        let at = |target: &Target| match target {
            Target::Element(i) => format!("element {i}"),
            Target::Point { x, y } => format!("({x}, {y})"),
        };
        match self {
            AppAction::Click {
                target,
                button,
                clicks,
                modifiers,
                ..
            } => {
                let held: String = modifiers
                    .iter()
                    .map(|m| format!("{m:?}+").to_lowercase())
                    .collect();
                let button = match button {
                    MouseButton::Left => "",
                    MouseButton::Right => "right-",
                    MouseButton::Middle => "middle-",
                };
                let kind = if *clicks == 2 {
                    "double-click"
                } else {
                    "click"
                };
                format!("{held}{button}{kind} {} in {app}", at(target))
            }
            AppAction::Drag { from, to } => {
                format!("drag {} to {} in {app}", at(from), at(to))
            }
            AppAction::Secondary { element, action } => {
                format!("{action} on element {element} in {app}")
            }
            AppAction::SetValue { element, .. } => format!("set element {element} in {app}"),
            AppAction::Type { text } => {
                format!("type {} characters in {app}", text.chars().count())
            }
            AppAction::Key { chord } => format!("press {} in {app}", chord.label),
            AppAction::Scroll {
                target,
                direction,
                amount,
            } => format!("scroll {direction:?} {amount} at {} in {app}", at(target)).to_lowercase(),
        }
    }
}

/// The wire shape of an app action: the tool name plus its fields.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppActionRequest {
    pub action: String,
    pub element_index: Option<serde_json::Value>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub button: Option<String>,
    pub clicks: Option<u8>,
    /// Keys held during a click: ctrl, shift, alt.
    pub modifiers: Option<Vec<String>>,
    pub pointer: Option<bool>,
    /// Where a drag ends.
    pub to_element_index: Option<serde_json::Value>,
    pub to_x: Option<f64>,
    pub to_y: Option<f64>,
    pub secondary_action: Option<String>,
    pub value: Option<serde_json::Value>,
    pub text: Option<String>,
    pub key: Option<String>,
    pub direction: Option<String>,
    pub amount: Option<u32>,
}

/// Element numbers arrive as numbers or as strings ("7").
fn element(value: &Option<serde_json::Value>) -> Result<Option<usize>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let parsed = match value {
        serde_json::Value::Number(n) => n.as_u64().map(|n| n as usize),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    };
    parsed
        .map(Some)
        .ok_or_else(|| format!("`element_index` is an element number, not {value}"))
}

fn target(request: &AppActionRequest, kind: &str) -> Result<Target, String> {
    place(&request.element_index, request.x, request.y, kind)
}

fn place(
    index: &Option<serde_json::Value>,
    x: Option<f64>,
    y: Option<f64>,
    kind: &str,
) -> Result<Target, String> {
    match (element(index)?, x, y) {
        (Some(index), None, None) => Ok(Target::Element(index)),
        (None, Some(x), Some(y)) => Ok(Target::Point { x, y }),
        _ => Err(format!(
            "a `{kind}` needs either `element_index` or both `x` and `y` (pixels of the app's \
             latest image)"
        )),
    }
}

impl AppActionRequest {
    pub fn parse(self) -> Result<AppAction, String> {
        let kind = self.action.trim().to_ascii_lowercase();
        let need_element = |name: &str| {
            element(&self.element_index)?.ok_or_else(|| format!("`{name}` needs `element_index`"))
        };
        Ok(match kind.as_str() {
            "click" => AppAction::Click {
                target: target(&self, "click")?,
                button: match self
                    .button
                    .as_deref()
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    None | Some("left") => MouseButton::Left,
                    Some("right") => MouseButton::Right,
                    Some("middle") => MouseButton::Middle,
                    Some(other) => {
                        return Err(format!("`button` is left, right or middle, not `{other}`"));
                    }
                },
                clicks: match self.clicks.unwrap_or(1) {
                    n @ (1 | 2) => n,
                    _ => return Err("`clicks` is 1 (single) or 2 (double)".into()),
                },
                modifiers: self
                    .modifiers
                    .iter()
                    .flatten()
                    .map(|name| match name.trim().to_ascii_lowercase().as_str() {
                        "ctrl" | "control" => Ok(Modifier::Ctrl),
                        "shift" => Ok(Modifier::Shift),
                        "alt" => Ok(Modifier::Alt),
                        other => Err(format!(
                            "`modifiers` are ctrl, shift and alt, not `{other}`"
                        )),
                    })
                    .collect::<Result<_, _>>()?,
                pointer: self.pointer.unwrap_or(false),
            },
            "drag" => AppAction::Drag {
                from: target(&self, "drag")?,
                to: place(&self.to_element_index, self.to_x, self.to_y, "drag").map_err(|_| {
                    "a `drag` needs its end: `to_element_index`, or both `to_x` and `to_y`"
                        .to_string()
                })?,
            },
            "perform_secondary_action" => AppAction::Secondary {
                element: need_element("perform_secondary_action")?,
                action: self
                    .secondary_action
                    .clone()
                    .filter(|a| !a.trim().is_empty())
                    .ok_or("`perform_secondary_action` needs `action`, one the element lists")?,
            },
            "set_value" => AppAction::SetValue {
                element: need_element("set_value")?,
                value: match &self.value {
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(serde_json::Value::Number(n)) => n.to_string(),
                    Some(serde_json::Value::Bool(b)) => b.to_string(),
                    _ => return Err("`set_value` needs `value`".into()),
                },
            },
            "type_text" => {
                let text = self
                    .text
                    .clone()
                    .filter(|t| !t.is_empty())
                    .ok_or("`type_text` needs non-empty `text`")?;
                if text.chars().count() > super::action::MAX_TEXT_CHARS {
                    return Err(format!(
                        "`text` is limited to {} characters per call",
                        super::action::MAX_TEXT_CHARS
                    ));
                }
                AppAction::Type { text }
            }
            "press_key" => AppAction::Key {
                chord: Chord::parse(self.key.as_deref().ok_or("`press_key` needs `key`")?)?,
            },
            "scroll" => AppAction::Scroll {
                target: target(&self, "scroll")?,
                direction: match self
                    .direction
                    .as_deref()
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("up") => ScrollDirection::Up,
                    Some("down") => ScrollDirection::Down,
                    Some("left") => ScrollDirection::Left,
                    Some("right") => ScrollDirection::Right,
                    _ => return Err("a `scroll` needs `direction`: up, down, left or right".into()),
                },
                amount: match self.amount.unwrap_or(1) {
                    n @ 1..=super::action::MAX_SCROLL => n,
                    _ => {
                        return Err(format!(
                            "`amount` is 1 to {} pages",
                            super::action::MAX_SCROLL
                        ));
                    }
                },
            },
            other => {
                return Err(format!(
                    "Unknown app action `{other}`. Use click, drag, \
                     perform_secondary_action, set_value, type_text, press_key or scroll."
                ));
            }
        })
    }
}

/// The tree as numbered, indented lines.
pub fn render_tree(nodes: &[Node], omitted: usize) -> String {
    let mut out = String::new();
    for (index, node) in nodes.iter().enumerate() {
        out.push_str(&format!("{index} {}{}", "  ".repeat(node.depth), node.role));
        if !node.label.is_empty() {
            out.push_str(&format!(" \"{}\"", node.label));
        }
        if node.secure {
            out.push_str(" (password)");
        } else if let Some(value) = node.value.as_deref().filter(|v| !v.is_empty()) {
            let shown: String = value.chars().take(MAX_VALUE_CHARS).collect();
            let more = value.chars().count().saturating_sub(MAX_VALUE_CHARS);
            out.push_str(&format!(" = \"{}\"", shown.replace('\n', "\\n")));
            if more > 0 {
                out.push_str(&format!(" …(+{more} chars)"));
            }
        }
        let flags: Vec<&str> = [
            (!node.enabled, "disabled"),
            (node.focused, "focused"),
            (node.selected, "selected"),
        ]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect();
        if !flags.is_empty() {
            out.push_str(&format!(" ({})", flags.join(", ")));
        }
        if !node.actions.is_empty() {
            out.push_str(&format!(" [{}]", node.actions.join(", ")));
        }
        out.push('\n');
    }
    if omitted > 0 {
        out.push_str(&format!(
            "… {omitted} more elements not listed; scroll or use a more specific part of the window\n"
        ));
    }
    out
}

/// What app-mode calls return.
#[derive(Debug, Clone)]
pub struct AppObservation {
    pub app: String,
    pub id: Option<String>,
    pub window_title: Option<String>,
    pub tree: String,
    pub png: Option<Vec<u8>>,
    pub image: Option<(u32, u32)>,
    pub action: Option<String>,
    pub changed: Option<bool>,
    pub note: String,
}

impl AppObservation {
    pub fn to_json(&self) -> serde_json::Value {
        let mut value = serde_json::json!({
            "app": self.app,
            "appId": self.id,
            "window": self.window_title,
            "action": self.action,
            "windowChanged": self.changed,
            "note": self.note,
            "tree": self.tree,
        });
        if let (Some(png), Some((width, height))) = (&self.png, self.image) {
            value["imageSize"] = serde_json::json!({ "width": width, "height": height });
            value["image"] = serde_json::json!({
                "mimeType": "image/png",
                "data": base64::engine::general_purpose::STANDARD.encode(png),
            });
        }
        value
    }
}

fn app_errors(error: anyhow::Error) -> ComputerUseError {
    if let Some(Foreground(reason)) = error.downcast_ref::<Foreground>() {
        return ComputerUseError::NeedsForeground(reason.clone());
    }
    if error.downcast_ref::<SecureField>().is_some() {
        return ComputerUseError::SecureInput;
    }
    super::platform(error)
}

impl ComputerUse {
    fn apps(&self) -> Result<&dyn AppDesktop, ComputerUseError> {
        self.apps.as_deref().ok_or(ComputerUseError::Unsupported)
    }

    /// Apps an agent can use, as text.
    pub fn list_apps(&self, caller: &str) -> Result<String, ComputerUseError> {
        let apps = self.apps()?;
        let _busy = self.begin(caller)?;
        let listed = apps.list().map_err(app_errors);
        self.view.send_modify(|view| view.busy = false);
        let mut out = String::new();
        for summary in listed? {
            let app = &summary.app.target;
            out.push_str(&format!(
                "{}{}{}{}\n",
                app.name,
                app.id
                    .as_deref()
                    .map(|id| format!(" ({id})"))
                    .unwrap_or_default(),
                match (summary.active, summary.hidden) {
                    (true, _) => " — active",
                    (_, true) => " — on the hidden desktop",
                    _ => "",
                },
                match protected::refusal(app) {
                    Some(_) => " — off limits",
                    None => "",
                },
            ));
        }
        out.push_str(&format!(
            "\nOther installed apps can be opened by name with get_app_state; they start {}.",
            if self.hidden_desktop.load(Ordering::SeqCst) {
                "on your hidden desktop, out of the user's way"
            } else {
                "in the background"
            }
        ));
        Ok(out)
    }

    /// Open `query` and look at its window.
    pub fn app_state(&self, caller: &str, query: &str) -> Result<AppObservation, ComputerUseError> {
        let apps = self.apps()?;
        let _busy = self.begin(caller)?;
        let result = self.open_app(apps, query).and_then(|app| {
            let expanded = self.with_session(app.pid, |s| s.expanded.clone()).flatten();
            self.look_app(apps, app, None, expanded, None)
        });
        self.finish_app(result)
    }

    /// Perform one action on `query`'s latest state.
    pub fn app_act(
        &self,
        caller: &str,
        query: &str,
        request: AppActionRequest,
    ) -> Result<AppObservation, ComputerUseError> {
        let action = request.parse().map_err(ComputerUseError::Invalid)?;
        let apps = self.apps()?;
        let _busy = self.begin(caller)?;
        let result = self
            .open_app(apps, query)
            .and_then(|app| self.act_app(apps, app, &action));
        self.finish_app(result)
    }

    fn open_app(&self, apps: &dyn AppDesktop, query: &str) -> Result<AppRef, ComputerUseError> {
        let app = apps
            .open(query, &|app| protected::refusal(app).is_none())
            .map_err(app_errors)?;
        if let Some(reason) = protected::refusal(&app.target) {
            return Err(ComputerUseError::Protected {
                app: app.target.name,
                reason,
            });
        }
        Ok(app)
    }

    fn with_session<T>(&self, pid: i32, f: impl FnOnce(&AppSession) -> T) -> Option<T> {
        let state = self.state.lock().unwrap();
        state.apps.by_pid.get(&pid).map(f)
    }

    fn act_app(
        &self,
        apps: &dyn AppDesktop,
        app: AppRef,
        action: &AppAction,
    ) -> Result<AppObservation, ComputerUseError> {
        let summary = action.summary(&app.target.name);
        // Hold the session (and so the element handles) while acting.
        let session = {
            let mut state = self.state.lock().unwrap();
            state.apps.by_pid.remove(&app.pid)
        }
        .ok_or_else(|| {
            ComputerUseError::Invalid(format!(
                "Call get_app_state for {} first: element numbers and image points come from \
                 its latest state.",
                app.target.name
            ))
        })?;
        let locate = |target: &Target| -> Result<Place, ComputerUseError> {
            match *target {
                Target::Element(index) => {
                    element_at(&session, index).map(|_| Place::Element(index))
                }
                Target::Point { x, y } => {
                    let (width, height) = session.image.ok_or_else(|| {
                        ComputerUseError::Invalid(
                            "This state has no window image; use element numbers.".into(),
                        )
                    })?;
                    if !(x.is_finite() && y.is_finite())
                        || x < 0.0
                        || y < 0.0
                        || x >= width as f64
                        || y >= height as f64
                    {
                        return Err(ComputerUseError::Invalid(format!(
                            "({x}, {y}) is outside the app's latest image, which is \
                             {width}x{height} pixels."
                        )));
                    }
                    Ok(Place::Point {
                        fx: (x + 0.5) / width as f64,
                        fy: (y + 0.5) / height as f64,
                    })
                }
            }
        };
        let resolve = |place: Place| -> anyhow::Result<Handle> {
            match place {
                Place::Element(index) => Ok(session.snapshot.elements[index].clone()),
                Place::Point { fx, fy } => apps.hit(&app, &session.snapshot, fx, fy),
            }
        };
        // What accessibility cannot do, the window may still take as pointer
        // input in the background. Only then is it the foreground's turn.
        let or_pointer = |tried: anyhow::Result<Performed>, input: Pointer<'_>| match tried {
            Err(error) if error.downcast_ref::<Foreground>().is_some() => apps
                .pointer(&app, &session.snapshot, &input)
                .unwrap_or(Err(error)),
            tried => tried,
        };
        let check_secure = |index: usize| match session.snapshot.nodes.get(index) {
            Some(node) if node.secure => Err(ComputerUseError::SecureInput),
            _ => Ok(()),
        };
        let performed = (|| {
            let performed = match action {
                AppAction::Click {
                    target,
                    button,
                    clicks,
                    modifiers,
                    pointer,
                } => {
                    let at = locate(target)?;
                    let tried = if *pointer || !modifiers.is_empty() {
                        Err(Foreground(
                            "clicks with keys held, or sent as pointer input, have no background \
                             route on this platform"
                                .into(),
                        )
                        .into())
                    } else {
                        resolve(at).and_then(|element| {
                            apps.perform(
                                &app,
                                Step::Click {
                                    element: &element,
                                    button: *button,
                                    clicks: *clicks,
                                },
                            )
                        })
                    };
                    or_pointer(
                        tried,
                        Pointer::Click {
                            at,
                            button: *button,
                            clicks: *clicks,
                            modifiers,
                        },
                    )
                }
                AppAction::Drag { from, to } => or_pointer(
                    Err(
                        Foreground("dragging has no background route on this platform".into())
                            .into(),
                    ),
                    Pointer::Drag {
                        from: locate(from)?,
                        to: locate(to)?,
                    },
                ),
                AppAction::Secondary {
                    element,
                    action: name,
                } => {
                    let handle = element_at(&session, *element)?;
                    apps.perform(
                        &app,
                        Step::Secondary {
                            element: &handle,
                            action: name,
                        },
                    )
                }
                AppAction::SetValue { element, value } => {
                    check_secure(*element)?;
                    let handle = element_at(&session, *element)?;
                    apps.perform(
                        &app,
                        Step::SetValue {
                            element: &handle,
                            value,
                        },
                    )
                }
                AppAction::Type { text } => apps.perform(&app, Step::Type { text }),
                AppAction::Key { chord } => apps.perform(&app, Step::Key { chord }),
                AppAction::Scroll {
                    target,
                    direction,
                    amount,
                } => {
                    let at = locate(target)?;
                    let tried = resolve(at).and_then(|element| {
                        apps.perform(
                            &app,
                            Step::Scroll {
                                element: &element,
                                direction: *direction,
                                amount: *amount,
                            },
                        )
                    });
                    or_pointer(
                        tried,
                        Pointer::Scroll {
                            at,
                            direction: *direction,
                            amount: *amount,
                        },
                    )
                }
            };
            performed.map_err(app_errors).map_err(|error| match error {
                // The real pointer belongs to the user's desktop.
                ComputerUseError::NeedsForeground(reason)
                    if apps.on_hidden_desktop(&app) == Some(true) =>
                {
                    ComputerUseError::NotWhileHidden(reason)
                }
                error => error,
            })
        })();
        let performed = match performed {
            Ok(performed) => performed,
            Err(error) => {
                // Nothing (or not all) happened: the state still stands.
                self.state
                    .lock()
                    .unwrap()
                    .apps
                    .by_pid
                    .insert(app.pid, session);
                return Err(error);
            }
        };
        if !self.enabled() {
            return Err(ComputerUseError::Stopped);
        }
        let expanded = performed.expand_menu.clone().or(session.expanded.clone());
        // Let the window settle: capture until two looks agree.
        self.sleep(self.timing.after_action)?;
        let started = std::time::Instant::now();
        let mut print = apps
            .capture(&app, &session.snapshot)
            .map(|p| pixels::fingerprint(&p));
        while print.is_some() && started.elapsed() < self.timing.settle_max {
            self.sleep(self.timing.settle_interval)?;
            let next = apps
                .capture(&app, &session.snapshot)
                .map(|p| pixels::fingerprint(&p));
            let settled = match (&print, &next) {
                (Some(a), Some(b)) => pixels::changed_fraction(a, b) < CHANGE_THRESHOLD,
                _ => true,
            };
            print = next;
            if settled {
                break;
            }
        }
        let before = session.print.clone();
        drop(session);
        self.look_app(apps, app, Some((summary, performed.how)), expanded, before)
    }

    /// Snapshot `app`, make it the app's session and describe it.
    fn look_app(
        &self,
        apps: &dyn AppDesktop,
        app: AppRef,
        action: Option<(String, String)>,
        expanded: Option<String>,
        before: Option<Fingerprint>,
    ) -> Result<AppObservation, ComputerUseError> {
        let snapshot = apps
            .snapshot(&app, expanded.as_deref())
            .map_err(app_errors)?;
        if !self.enabled() {
            return Err(ComputerUseError::Stopped);
        }
        let tree = render_tree(&snapshot.nodes, snapshot.omitted);
        let (png, image, print, missing) = match &snapshot.pixels {
            Ok(pixels) => {
                let (width, height) = fit(pixels.width, pixels.height, 1.0);
                let resized = pixels::resample(pixels, width, height);
                let png = pixels::encode_png(&resized).map_err(super::platform)?;
                (
                    Some(png),
                    Some((width, height)),
                    Some(pixels::fingerprint(pixels)),
                    None,
                )
            }
            Err(why) => (None, None, None, Some(why.clone())),
        };
        let changed = match (&before, &print) {
            (Some(a), Some(b)) => Some(pixels::changed_fraction(a, b) >= CHANGE_THRESHOLD),
            _ => None,
        };
        let hidden = apps.on_hidden_desktop(&app);
        let place = match hidden {
            Some(true) => "on your hidden desktop, where the user does not see it",
            Some(false) => "on the user's desktop, in the background",
            None => "in the background",
        };
        let mut note = match (&action, changed) {
            (None, _) => format!(
                "{} {place}. Act on an element by its number (preferred) or on a point \
                 of this image ({}); your pointer actions do not move the user's pointer. Numbers \
                 refer to this state only.",
                app.target.name,
                image
                    .map(|(w, h)| format!("{w}x{h} pixels"))
                    .unwrap_or_else(|| "no image".into()),
            ),
            (Some((_, how)), Some(true)) => format!("{how}. The window changed."),
            (Some((_, how)), Some(false)) if hidden == Some(true) => {
                format!("{how}. The window did not visibly change; check the tree.")
            }
            (Some((_, how)), Some(false)) => format!(
                "{how}. The window did not visibly change; check the tree, and if the step \
                 needed the app in front, use the whole-screen tools (screenshot, \
                 computer_action)."
            ),
            (Some((_, how)), None) => format!("{how}."),
        };
        if let Some(missing) = missing {
            note.push_str(&format!(" No window image: {missing}."));
        }
        let observation = AppObservation {
            app: app.target.name.clone(),
            id: app.target.id.clone(),
            window_title: snapshot.window_title.clone(),
            tree,
            png,
            image,
            action: action.map(|(summary, _)| summary),
            changed,
            note,
        };
        self.state.lock().unwrap().apps.by_pid.insert(
            app.pid,
            AppSession {
                app,
                snapshot,
                print,
                image,
                expanded,
            },
        );
        Ok(observation)
    }

    pub(super) fn finish_app(
        &self,
        result: Result<AppObservation, ComputerUseError>,
    ) -> Result<AppObservation, ComputerUseError> {
        let enabled = self.enabled();
        let permissions = self.desktop.permissions();
        let next_id = {
            let mut state = self.state.lock().unwrap();
            state.next_id += 1;
            state.next_id
        };
        self.view.send_modify(|view| {
            view.busy = false;
            view.permissions = permissions;
            match &result {
                Ok(seen) if enabled => {
                    if seen.app != super::desktop_tool::NO_APP {
                        view.app = Some(seen.app.clone());
                    } else if seen.png.is_some() {
                        // A whole display: the picture is no longer of the app.
                        view.app = None;
                    }
                    view.last_action = seen.action.clone();
                    view.last_note = Some(seen.note.clone());
                    if let (Some(png), Some((width, height))) = (&seen.png, seen.image) {
                        view.frame = Some(ViewFrame {
                            id: next_id,
                            kind: FrameKind::App,
                            width,
                            height,
                            png: base64::engine::general_purpose::STANDARD.encode(png),
                        });
                    }
                }
                Ok(_) => {}
                Err(error) => view.last_note = Some(error.to_string()),
            }
        });
        result
    }
}

fn element_at(session: &AppSession, index: usize) -> Result<Handle, ComputerUseError> {
    session
        .snapshot
        .elements
        .get(index)
        .cloned()
        .ok_or_else(|| {
            ComputerUseError::Invalid(format!(
                "{} has no element {index} in its latest state (0 to {}). Use a number from the \
                 latest get_app_state or action result.",
                session.app.target.name,
                session.snapshot.elements.len().saturating_sub(1)
            ))
        })
}
