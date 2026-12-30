//! Computer Use: an agent on this machine sees the primary display and
//! operates it, one action at a time.
//!
//! The loop is look → act → look. [`ComputerUse::screenshot`] captures the
//! display and makes that image the current [`Frame`]. [`ComputerUse::act`]
//! performs exactly one [`Action`] with coordinates in the current frame's
//! pixels, waits for the screen to settle, and returns a new screenshot. A
//! zoom is the one action that does not touch the screen: it captures a region
//! at higher magnification and makes that zoom image the frame for the next
//! action.
//!
//! The engine owns capture and input injection; the UI only shows the
//! viewport and flips the switch. Rules enforced here rather than left to the
//! model:
//!
//! - Off until the user turns it on. The main switch is kept across engine
//!   restarts ([`saved`]), so an update doesn't turn it off; the clipboard
//!   and copied-password switches are not. While off nothing is captured or injected, and turning it off stops an action
//!   between input events.
//! - Look first. Every action needs a frame, so the first input always
//!   follows a screenshot; the engine never focuses or raises a window itself.
//! - One action per call, one call at a time. A request with fields from a
//!   second action is refused, and a call that arrives while another runs is
//!   refused rather than queued.
//! - No nudging. A click that showed no change may not be followed by a
//!   click a few pixels away on a full screenshot; zoom in and aim instead.
//! - One agent at a time. The first caller holds the display until it has
//!   been idle for [`LEASE_IDLE`].
//! - Hands off some apps. Input never goes to Halterio itself, terminals,
//!   password managers or authentication prompts ([`protected`]), and nothing
//!   is typed while a password field holds secure input.
//!
//! Windows (GDI capture, `SendInput` injection) and macOS (ScreenCaptureKit
//! capture, CGEvent injection, behind the Screen Recording and Accessibility
//! permissions); other platforms report `supported: false`.
//!
//! On Windows and macOS there is also app mode ([`apps`]): the agent uses
//! one app's window in the background through its accessibility tree (UI
//! Automation, the macOS accessibility API), the way Codex's Computer Use
//! does, and the whole-screen loop above is the fallback.
//!
//! Every platform also has the `desktop` tool ([`desktop_tool`]): agent-desktop,
//! shipped beside the engine, behind these same rules. On Linux it is the only
//! way in; there is no whole-screen mode there.

mod action;
pub mod apps;
mod desktop_preview;
mod desktop_tool;
#[cfg(all(test, unix))]
mod desktop_tool_tests;
mod geometry;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_apps;
mod pixels;
pub mod protected;
mod saved;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_apps;
#[cfg(windows)]
mod windows_capture;
#[cfg(windows)]
mod windows_front;
#[cfg(windows)]
mod windows_hidden;
#[cfg(windows)]
mod windows_input;
#[cfg(windows)]
mod windows_lift;
#[cfg(windows)]
mod windows_popups;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

pub use action::{
    Action, ActionRequest, Chord, InputEvent, Key, Modifier, MouseButton, NamedKey, ScrollDirection,
};
pub use geometry::{Frame, FrameKind, ScreenPoint, ScreenRect};
pub use pixels::Rgba;

use action::{FramePoint, Lowering};
use pixels::Fingerprint;
use protected::TargetApp;

/// A caller that stays quiet this long gives up the display.
pub const LEASE_IDLE: Duration = Duration::from_secs(120);
/// A click this close (screen pixels) to a click that changed nothing is a nudge.
pub const NUDGE_RADIUS: f64 = 24.0;
/// Share of fingerprint cells that must differ before the screen "changed".
const CHANGE_THRESHOLD: f32 = 0.002;

/// The platform: the primary display and its input queue.
pub trait Desktop: Send + Sync + 'static {
    fn supported(&self) -> bool {
        true
    }
    /// The primary display in physical pixels.
    fn display(&self) -> anyhow::Result<ScreenRect>;
    /// Pixels of `region`, which lies inside [`Desktop::display`]. A missing
    /// OS permission is reported as a [`MissingPermission`] error.
    fn capture(&self, region: ScreenRect) -> anyhow::Result<Rgba>;
    /// Inject one event. Never called with [`InputEvent::Pause`].
    fn send(&self, event: &InputEvent) -> anyhow::Result<()>;
    /// The OS permissions Computer Use needs here and whether each is granted.
    fn permissions(&self) -> Vec<Permission> {
        Vec::new()
    }
    /// Ask the OS to prompt the user for the permissions still missing.
    fn request_permissions(&self) {}
    /// The app that would receive input at `at`, or the focused app (which
    /// receives typing and keys) for `None`. `None` when unknown.
    fn target(&self, _at: Option<ScreenPoint>) -> Option<TargetApp> {
        None
    }
    /// A password field holds secure keyboard input.
    fn secure_input(&self) -> bool {
        false
    }
    /// The app that would receive input at a point in the global coordinates
    /// agent-desktop uses, where those are known to match the OS's. `None`
    /// sends the caller to the CLI's own window list, in the same coordinates.
    fn target_at(&self, _x: f64, _y: f64) -> Option<TargetApp> {
        None
    }
    /// The clipboard holds something its owner marked as a password.
    fn clipboard_concealed(&self) -> bool {
        false
    }
}

/// An OS permission Computer Use depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionKind {
    /// macOS Screen Recording: needed to look.
    ScreenRecording,
    /// macOS Accessibility: needed to click, type and scroll.
    Accessibility,
}

impl PermissionKind {
    pub fn label(self) -> &'static str {
        match self {
            PermissionKind::ScreenRecording => "Screen Recording",
            PermissionKind::Accessibility => "Accessibility",
        }
    }

    /// The System Settings pane where the user grants it.
    pub fn settings_url(self) -> &'static str {
        match self {
            PermissionKind::ScreenRecording => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            PermissionKind::Accessibility => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
        }
    }

    fn pane(self) -> &'static str {
        match self {
            PermissionKind::ScreenRecording => "Screen & System Audio Recording",
            PermissionKind::Accessibility => "Accessibility",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Permission {
    pub kind: PermissionKind,
    pub granted: bool,
}

/// A [`Desktop`] error: the OS refused because `0` is not granted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{} permission is missing", .0.label())]
pub struct MissingPermission(pub PermissionKind);

/// How long to let the screen settle. Tests run with [`Timing::instant`].
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Before the first look after an action.
    pub after_action: Duration,
    /// Between looks while the screen is still changing.
    pub settle_interval: Duration,
    /// Upper bound on settling; animations and video never settle.
    pub settle_max: Duration,
    /// Whether [`InputEvent::Pause`]s and waits really sleep.
    pub sleeps: bool,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            after_action: Duration::from_millis(300),
            settle_interval: Duration::from_millis(150),
            settle_max: Duration::from_millis(1500),
            sleeps: true,
        }
    }
}

impl Timing {
    pub fn instant() -> Self {
        Timing {
            after_action: Duration::ZERO,
            settle_interval: Duration::ZERO,
            settle_max: Duration::ZERO,
            sleeps: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ComputerUseError {
    #[error("Computer Use is not available on this platform yet.")]
    Unsupported,
    #[error(
        "Computer Use is off. Ask the user to turn it on in Halterio (Settings → Computer Use); \
         nothing was captured or sent."
    )]
    Disabled,
    #[error(
        "Another Computer Use call is still running. Send one action at a time and wait for its screenshot."
    )]
    Busy,
    #[error("Computer Use is in use by another agent ({0}). Try again when it is done.")]
    InUse(String),
    #[error(
        "Reading the clipboard and notifications is off. Ask the user to turn on Clipboard and \
         notifications in Settings → Computer Use; nothing was read or sent."
    )]
    PersonalDataOff,
    #[error("Take a screenshot first: look at the screen before the first action.")]
    NoFrame,
    #[error(
        "Image {given} is not the latest one (the latest is {current}). Coordinates must come \
         from the most recent screenshot or zoom."
    )]
    StaleFrame { given: u64, current: u64 },
    #[error(
        "The last click, {distance:.0} px from here, showed no visible change. Do not correct a \
         miss by nudging coordinates: wait and look again, or zoom into the target and click \
         using the zoom image's pixels."
    )]
    Nudge { distance: f64 },
    #[error("Computer Use was turned off during the action; the rest of it was not sent.")]
    Stopped,
    #[error(
        "macOS has not given Halterio {} permission, so {}. Ask the user to allow Halterio in \
         System Settings → Privacy & Security → {} (Settings → Computer Use in Halterio links \
         there). If it is already allowed, macOS may apply it only after Halterio restarts: \
         quit Halterio, end the Halterio Engine process, and open Halterio again.",
        .0.label(),
        match .0 {
            PermissionKind::ScreenRecording => "nothing was captured",
            PermissionKind::Accessibility => "no input was sent",
        },
        .0.pane()
    )]
    Permission(PermissionKind),
    #[error(
        "{app} is off limits to Computer Use: {reason}. Nothing was sent. Ask the user to do this \
         step themselves, or switch to another app first."
    )]
    Protected { app: String, reason: &'static str },
    #[error(
        "A password field has secure keyboard input on, so nothing was typed. Ask the user to \
         enter it themselves."
    )]
    SecureInput,
    #[error(
        "This step needs the app in front: {0}. Use the whole-screen tools (screenshot, then \
         computer_action), which move the user's pointer, or ask the user."
    )]
    NeedsForeground(String),
    #[error(
        "This step needs the app in front: {0}. The app is on your hidden desktop, where the \
         user's pointer and the whole-screen tools don't reach. Try another way to the same \
         result (a menu, a shortcut, the keyboard), or ask the user to turn off the hidden \
         desktop in Settings → Computer Use, which closes the app."
    )]
    NotWhileHidden(String),
    #[error("There is no hidden desktop on this platform.")]
    NoHiddenDesktop,
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Platform(String),
}

/// What the model gets back from every call.
#[derive(Debug, Clone)]
pub struct Observation {
    pub frame: Frame,
    pub png: Vec<u8>,
    /// The action that preceded this look, if any.
    pub action: Option<String>,
    /// Whole-screen change since the previous whole-screen look.
    pub changed_fraction: Option<f32>,
    pub note: String,
}

impl Observation {
    pub fn screen_changed(&self) -> Option<bool> {
        self.changed_fraction.map(|f| f >= CHANGE_THRESHOLD)
    }

    /// The RPC/MCP result: metadata plus the image as base64 PNG.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "frame": self.frame,
            "action": self.action,
            "screenChanged": self.screen_changed(),
            "changedFraction": self.changed_fraction,
            "note": self.note,
            "image": {
                "mimeType": "image/png",
                "data": base64::engine::general_purpose::STANDARD.encode(&self.png),
            },
        })
    }
}

/// The viewport's view of Computer Use, streamed by `WatchComputerUse`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUseView {
    pub supported: bool,
    pub enabled: bool,
    /// The agent holding the display.
    pub owner: Option<String>,
    pub busy: bool,
    pub last_action: Option<String>,
    pub last_note: Option<String>,
    pub frame: Option<ViewFrame>,
    /// The app an agent is using in app mode, while `frame` shows its window.
    #[serde(default)]
    pub app: Option<String>,
    /// Agents may use the clipboard and notifications. Off until the user
    /// turns it on, and it goes off with Computer Use.
    #[serde(default)]
    pub personal_data: bool,
    /// Agents may read a clipboard its owner marked as a password. The user's
    /// own say-so, on top of `personal_data`, and it goes off with that.
    #[serde(default)]
    pub clipboard_secrets: bool,
    /// The user's switch for a desktop of the agents' own, out of sight
    /// (Windows, experimental). `None` where there is no such thing.
    #[serde(default)]
    pub hidden_desktop: Option<bool>,
    /// The OS permissions this platform needs, granted or not (macOS).
    #[serde(default)]
    pub permissions: Vec<Permission>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewFrame {
    pub id: u64,
    pub kind: FrameKind,
    pub width: u32,
    pub height: u32,
    /// Base64 PNG.
    pub png: String,
}

struct Lease {
    caller: String,
    last: Instant,
}

/// The last click that showed no change, for the nudge rule.
struct Miss {
    at: ScreenPoint,
}

#[derive(Default)]
struct State {
    next_id: u64,
    frame: Option<Frame>,
    /// Fingerprint of the latest whole-screen look.
    screen_print: Option<Fingerprint>,
    lease: Option<Lease>,
    miss: Option<Miss>,
    /// App mode: the latest state of each app in use.
    apps: apps::AppSessions,
    /// The `desktop` tool: the refs and windows the holder has seen.
    desktop: halterio_agent_desktop::Session,
}

pub struct ComputerUse {
    desktop: Box<dyn Desktop>,
    /// App mode, where the platform has it.
    apps: Option<Box<dyn apps::AppDesktop>>,
    /// The agent-desktop CLI, where this install ships it.
    sidecar: Option<Arc<halterio_agent_desktop::Sidecar>>,
    timing: Timing,
    enabled: AtomicBool,
    /// The second switch: the clipboard and notifications.
    personal_data: AtomicBool,
    /// The third: copied passwords, on top of the second.
    clipboard_secrets: AtomicBool,
    /// The user's choice to have agents open apps on a desktop of their own.
    /// It counts while Computer Use is on.
    hidden_desktop: AtomicBool,
    /// Held for the whole of a call: one look or action at a time.
    busy: Mutex<()>,
    state: Mutex<State>,
    view: watch::Sender<ComputerUseView>,
    /// Keeps the side pane's picture current while the `desktop` tool works.
    preview: desktop_preview::Preview,
}

/// The process-wide instance: there is one primary display and one input
/// queue, however many RPC services the engine builds.
pub fn service() -> &'static Arc<ComputerUse> {
    static SERVICE: OnceLock<Arc<ComputerUse>> = OnceLock::new();
    SERVICE.get_or_init(|| {
        let service = ComputerUse::new(platform_desktop(), Timing::default())
            .with_agent_desktop(desktop_tool::locate());
        #[cfg(target_os = "macos")]
        let service = service.with_apps(Box::new(macos_apps::MacApps::new()));
        #[cfg(windows)]
        let service = service.with_apps(Box::new(windows_hidden::Desktops::new()));
        service.recall_hidden_desktop();
        Arc::new(service)
    })
}

/// Save the switch in this data directory from now on, and turn Computer Use
/// back on if the user left it on. The first call wins: later engine
/// assemblies in this process share the one service. The service itself is
/// only built if it has to be on.
pub fn restore(data_dir: &std::path::Path) {
    if !saved::bind(data_dir) {
        return;
    }
    let saved = saved::load();
    #[cfg(windows)]
    if !(saved.enabled && saved.hidden_desktop) {
        windows_hidden::sweep();
    }
    if saved.enabled {
        service().turn_back_on();
    }
}

/// The Computer Use RPC methods.
pub fn is_method(method: &str) -> bool {
    use halterio_rpc::methods;
    matches!(
        method,
        methods::COMPUTER_USE_STATUS
            | methods::SET_COMPUTER_USE_ENABLED
            | methods::SET_COMPUTER_USE_PERSONAL_DATA
            | methods::SET_COMPUTER_USE_CLIPBOARD_SECRETS
            | methods::SET_COMPUTER_USE_HIDDEN_DESKTOP
            | methods::WATCH_COMPUTER_USE
            | methods::COMPUTER_USE_SCREENSHOT
            | methods::COMPUTER_USE_ACTION
            | methods::COMPUTER_USE_APPS
            | methods::COMPUTER_USE_APP_STATE
            | methods::COMPUTER_USE_APP_ACTION
            | methods::COMPUTER_USE_DESKTOP
    )
}

/// Wrap the service the device-room relay serves so remote peers can neither
/// flip the switch nor see or drive this screen.
pub fn refuse_over_relay(
    inner: Arc<dyn halterio_rpc::RpcService>,
) -> Arc<dyn halterio_rpc::RpcService> {
    struct LocalOnly(Arc<dyn halterio_rpc::RpcService>);

    #[async_trait::async_trait]
    impl halterio_rpc::RpcService for LocalOnly {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<halterio_rpc::RpcReply, halterio_rpc::RpcError> {
            if is_method(method) {
                return Err(halterio_rpc::RpcError::Failed(
                    "Computer Use is only available on the device itself".into(),
                ));
            }
            self.0.handle(method, params).await
        }
    }

    Arc::new(LocalOnly(inner))
}

#[cfg(windows)]
fn platform_desktop() -> Box<dyn Desktop> {
    Box::new(windows::WindowsDesktop)
}

#[cfg(target_os = "macos")]
fn platform_desktop() -> Box<dyn Desktop> {
    Box::new(macos::MacDesktop::new())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_desktop() -> Box<dyn Desktop> {
    /// No whole-screen mode here. Computer Use is the `desktop` tool, so it's
    /// supported exactly when this install has the CLI.
    struct NoScreen {
        tool: bool,
    }
    const USE_THE_TOOL: &str = "There is no whole-screen mode on this platform. Use the desktop \
                                tool, which works in one app through its accessibility tree.";
    impl Desktop for NoScreen {
        fn supported(&self) -> bool {
            self.tool
        }
        fn display(&self) -> anyhow::Result<ScreenRect> {
            anyhow::bail!(USE_THE_TOOL)
        }
        fn capture(&self, _: ScreenRect) -> anyhow::Result<Rgba> {
            anyhow::bail!(USE_THE_TOOL)
        }
        fn send(&self, _: &InputEvent) -> anyhow::Result<()> {
            anyhow::bail!(USE_THE_TOOL)
        }
    }
    Box::new(NoScreen {
        tool: desktop_tool::locate().is_some(),
    })
}

fn platform(error: anyhow::Error) -> ComputerUseError {
    match error.downcast_ref::<MissingPermission>() {
        Some(MissingPermission(kind)) => ComputerUseError::Permission(*kind),
        None => ComputerUseError::Platform(format!("{error:#}")),
    }
}

/// Chords the system handles whichever app is focused (Spotlight, the app
/// switcher; on Windows also Start and Alt+Tab): the way an agent leaves a
/// protected app by keyboard.
fn system_chord(chord: &Chord) -> bool {
    let command = |m: &[Modifier]| chord.modifiers == m;
    match chord.key {
        Key::Named(NamedKey::Space) => command(&[Modifier::Win]),
        Key::Named(NamedKey::Tab) => {
            command(&[Modifier::Win])
                || command(&[Modifier::Win, Modifier::Shift])
                || (cfg!(windows)
                    && (command(&[Modifier::Alt]) || command(&[Modifier::Alt, Modifier::Shift])))
        }
        Key::Modifier(Modifier::Win) => cfg!(windows) && chord.modifiers.is_empty(),
        _ => false,
    }
}

impl ComputerUse {
    pub fn new(desktop: Box<dyn Desktop>, timing: Timing) -> Self {
        let view = ComputerUseView {
            supported: desktop.supported(),
            permissions: desktop.permissions(),
            ..Default::default()
        };
        let view = watch::Sender::new(view);
        ComputerUse {
            desktop,
            apps: None,
            timing,
            enabled: AtomicBool::new(false),
            personal_data: AtomicBool::new(false),
            clipboard_secrets: AtomicBool::new(false),
            hidden_desktop: AtomicBool::new(false),
            busy: Mutex::new(()),
            state: Mutex::new(State::default()),
            preview: desktop_preview::Preview::new(view.clone()),
            view,
            sidecar: None,
        }
    }

    /// Add app mode.
    pub fn with_apps(mut self, apps: Box<dyn apps::AppDesktop>) -> Self {
        if apps.has_hidden_desktop() {
            self.view
                .send_modify(|view| view.hidden_desktop = Some(false));
        }
        self.apps = Some(apps);
        self
    }

    pub fn app_mode(&self) -> bool {
        self.apps.is_some()
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// The hidden desktop as the user left it; made once Computer Use is on.
    fn recall_hidden_desktop(&self) {
        if self.view().hidden_desktop.is_some() && saved::load().hidden_desktop {
            self.hidden_desktop.store(true, Ordering::SeqCst);
            self.view
                .send_modify(|view| view.hidden_desktop = Some(true));
        }
    }

    /// The saved switch said on. The user's earlier go-ahead stands, but no
    /// OS prompt pops up on its own at start-up: missing permissions show in
    /// Settings.
    fn turn_back_on(&self) {
        if self.desktop.supported() && !self.enabled() {
            tracing::info!("computer use: on again, as the user left it");
            self.apply_enabled(true);
        }
    }

    /// The user's switch. Turning it off forgets the frame and the lease, so
    /// turning it back on starts with a fresh look. The choice is saved, so
    /// it outlasts an engine restart.
    pub fn set_enabled(&self, enabled: bool) -> Result<(), ComputerUseError> {
        if enabled && !self.desktop.supported() {
            return Err(ComputerUseError::Unsupported);
        }
        if enabled {
            // Turning it on is the user's go-ahead; the OS prompts for
            // whatever is still missing, attributed to Halterio.
            self.desktop.request_permissions();
        }
        saved::store(|saved| saved.enabled = enabled);
        self.apply_enabled(enabled);
        Ok(())
    }

    fn apply_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
        if enabled {
            if self.hidden_desktop.load(Ordering::SeqCst)
                && let Err(error) = self.arrange(true)
            {
                // Off for this run, and shown as off. The saved choice stays.
                tracing::warn!(%error, "computer use: no hidden desktop");
                self.hidden_desktop.store(false, Ordering::SeqCst);
                self.view
                    .send_modify(|view| view.hidden_desktop = Some(false));
            }
            self.preview.start();
        } else {
            self.preview.stop();
            self.personal_data.store(false, Ordering::SeqCst);
            self.clipboard_secrets.store(false, Ordering::SeqCst);
            let mut state = self.state.lock().unwrap();
            let next_id = state.next_id;
            *state = State {
                next_id,
                ..State::default()
            };
            drop(state);
            if let Some(sidecar) = &self.sidecar {
                sidecar.forget();
            }
        }
        let permissions = self.desktop.permissions();
        self.view.send_modify(|view| {
            view.enabled = enabled;
            view.permissions = permissions;
            if !enabled {
                view.owner = None;
                view.frame = None;
                view.app = None;
                view.last_action = None;
                view.last_note = None;
                view.personal_data = false;
                view.clipboard_secrets = false;
            }
        });
        if !enabled && self.hidden_desktop.load(Ordering::SeqCst) {
            // Nobody could see or close what is open there.
            let _ = self.arrange(false);
        }
    }

    fn arrange(&self, hidden: bool) -> anyhow::Result<()> {
        match &self.apps {
            Some(apps) => apps.set_hidden_desktop(hidden),
            None => Ok(()),
        }
    }

    /// The user's switch for a desktop of the agents' own. Saved, like the
    /// main one. Turning it off closes what is open there, which may take a
    /// few seconds.
    pub fn set_hidden_desktop(&self, on: bool) -> Result<(), ComputerUseError> {
        if !self.apps.as_ref().is_some_and(|a| a.has_hidden_desktop()) {
            return Err(ComputerUseError::NoHiddenDesktop);
        }
        if self.enabled() {
            self.arrange(on).map_err(platform)?;
        }
        self.hidden_desktop.store(on, Ordering::SeqCst);
        saved::store(|saved| saved.hidden_desktop = on);
        self.view.send_modify(|view| view.hidden_desktop = Some(on));
        Ok(())
    }

    /// The user's switch for the clipboard and notifications, which only
    /// counts while Computer Use is on.
    pub fn set_personal_data(&self, enabled: bool) -> Result<(), ComputerUseError> {
        if enabled && !self.enabled() {
            return Err(ComputerUseError::Disabled);
        }
        self.personal_data.store(enabled, Ordering::SeqCst);
        if !enabled {
            self.clipboard_secrets.store(false, Ordering::SeqCst);
        }
        self.view.send_modify(|view| {
            view.personal_data = enabled;
            view.clipboard_secrets &= enabled;
        });
        Ok(())
    }

    /// The user's switch for copied passwords. Only the user can set it: it
    /// isn't reachable from a tool, because the engine can't tell an agent
    /// saying the user agreed from the user agreeing.
    pub fn set_clipboard_secrets(&self, enabled: bool) -> Result<(), ComputerUseError> {
        if enabled && !self.personal_data.load(Ordering::SeqCst) {
            return Err(ComputerUseError::PersonalDataOff);
        }
        self.clipboard_secrets.store(enabled, Ordering::SeqCst);
        self.view
            .send_modify(|view| view.clipboard_secrets = enabled);
        Ok(())
    }

    pub fn view(&self) -> ComputerUseView {
        self.view.borrow().clone()
    }

    /// Re-read the OS permissions, which the user grants outside Halterio,
    /// and publish them if they changed.
    pub fn refresh_permissions(&self) {
        let permissions = self.desktop.permissions();
        self.view.send_if_modified(|view| {
            let changed = view.permissions != permissions;
            view.permissions = permissions;
            changed
        });
    }

    pub fn watch(&self) -> watch::Receiver<ComputerUseView> {
        self.view.subscribe()
    }

    /// Look at the whole primary display.
    pub fn screenshot(&self, caller: &str) -> Result<Observation, ComputerUseError> {
        let _busy = self.begin(caller)?;
        let result = self.look(None, None);
        self.finish(result)
    }

    /// Perform one action (`frame`: the image id its coordinates came from).
    pub fn act(
        &self,
        caller: &str,
        request: ActionRequest,
        frame: Option<u64>,
    ) -> Result<Observation, ComputerUseError> {
        let action = request.parse().map_err(ComputerUseError::Invalid)?;
        let _busy = self.begin(caller)?;
        let result = self.perform(&action, frame);
        self.finish(result)
    }

    /// Admission: switch on, not busy, display not held by someone else.
    fn begin(&self, caller: &str) -> Result<std::sync::MutexGuard<'_, ()>, ComputerUseError> {
        if !self.desktop.supported() {
            return Err(ComputerUseError::Unsupported);
        }
        if !self.enabled() {
            return Err(ComputerUseError::Disabled);
        }
        let busy = match self.busy.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return Err(ComputerUseError::Busy),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        };
        {
            let mut state = self.state.lock().unwrap();
            let now = Instant::now();
            match &mut state.lease {
                Some(lease) if lease.caller == caller => lease.last = now,
                Some(lease) if now.duration_since(lease.last) < LEASE_IDLE => {
                    return Err(ComputerUseError::InUse(lease.caller.clone()));
                }
                _ => {
                    // A new holder never inherits the previous holder's image.
                    state.frame = None;
                    state.miss = None;
                    state.apps.clear();
                    state.desktop.clear();
                    state.lease = Some(Lease {
                        caller: caller.to_string(),
                        last: now,
                    });
                }
            }
        }
        self.view.send_modify(|view| {
            view.busy = true;
            view.owner = Some(caller.to_string());
        });
        Ok(busy)
    }

    fn finish(
        &self,
        result: Result<Observation, ComputerUseError>,
    ) -> Result<Observation, ComputerUseError> {
        let enabled = self.enabled();
        let permissions = self.desktop.permissions();
        self.view.send_modify(|view| {
            view.busy = false;
            view.permissions = permissions;
            match &result {
                Ok(seen) if enabled => {
                    view.app = None;
                    view.last_action = seen.action.clone();
                    view.last_note = Some(seen.note.clone());
                    view.frame = Some(ViewFrame {
                        id: seen.frame.id,
                        kind: seen.frame.kind,
                        width: seen.frame.width,
                        height: seen.frame.height,
                        png: base64::engine::general_purpose::STANDARD.encode(&seen.png),
                    });
                }
                Ok(_) => {}
                Err(error) => view.last_note = Some(error.to_string()),
            }
        });
        result
    }

    fn perform(
        &self,
        action: &Action,
        frame_id: Option<u64>,
    ) -> Result<Observation, ComputerUseError> {
        let frame = {
            let state = self.state.lock().unwrap();
            let frame = state.frame.ok_or(ComputerUseError::NoFrame)?;
            if let Some(given) = frame_id.filter(|given| *given != frame.id) {
                return Err(ComputerUseError::StaleFrame {
                    given,
                    current: frame.id,
                });
            }
            frame
        };
        let to_screen = |p: &FramePoint| {
            frame
                .to_screen(p.x, p.y)
                .map_err(|e| ComputerUseError::Invalid(e.to_string()))
        };
        let summary = action.summary();
        let events = match action {
            Action::Zoom {
                x,
                y,
                width,
                height,
            } => return self.zoom(&frame, *x, *y, *width, *height, summary),
            Action::Wait { seconds } => {
                self.sleep(Duration::from_secs_f64(*seconds))?;
                return self.look(Some(summary), None);
            }
            Action::Click { at, button, clicks } => {
                let at = to_screen(at)?;
                self.check_target(Some(at))?;
                self.check_nudge(&frame, at)?;
                action::lower(Lowering::Click {
                    at,
                    button: *button,
                    clicks: *clicks,
                })
            }
            Action::Move { at } => action::lower(Lowering::Move(to_screen(at)?)),
            Action::Drag { from, to } => {
                let (from, to) = (to_screen(from)?, to_screen(to)?);
                self.check_target(Some(from))?;
                self.check_target(Some(to))?;
                action::lower(Lowering::Drag(from, to))
            }
            Action::Scroll {
                at,
                direction,
                amount,
            } => {
                let at = to_screen(at)?;
                self.check_target(Some(at))?;
                action::lower(Lowering::Scroll {
                    at,
                    direction: *direction,
                    amount: *amount,
                })
            }
            Action::Type { text } => {
                self.check_keyboard()?;
                action::lower(Lowering::Type(text))
            }
            Action::Key { chord } => {
                if !system_chord(chord) {
                    self.check_keyboard()?;
                }
                action::lower(Lowering::Key(chord))
            }
        };
        if let Err(error) = self.inject(&events) {
            // Part of the action may have landed: the old image no longer
            // describes the screen.
            self.state.lock().unwrap().frame = None;
            return Err(error);
        }
        let clicked = match action {
            Action::Click { .. } => events.iter().find_map(|e| match e {
                InputEvent::MoveTo(p) => Some(*p),
                _ => None,
            }),
            _ => None,
        };
        self.sleep(self.timing.after_action)?;
        self.look(Some(summary), clicked)
    }

    /// Refuse input bound for a [`protected`] app.
    fn check_target(&self, at: Option<ScreenPoint>) -> Result<(), ComputerUseError> {
        let Some(app) = self.desktop.target(at) else {
            return Ok(());
        };
        match protected::refusal(&app) {
            Some(reason) => Err(ComputerUseError::Protected {
                app: app.name,
                reason,
            }),
            None => Ok(()),
        }
    }

    /// Typing and keys go to the focused app, never into a secure field.
    fn check_keyboard(&self) -> Result<(), ComputerUseError> {
        if self.desktop.secure_input() {
            return Err(ComputerUseError::SecureInput);
        }
        self.check_target(None)
    }

    fn check_nudge(&self, frame: &Frame, at: ScreenPoint) -> Result<(), ComputerUseError> {
        if frame.kind == FrameKind::Zoom {
            return Ok(());
        }
        let state = self.state.lock().unwrap();
        match &state.miss {
            Some(miss) => {
                let distance = miss.at.distance(&at);
                if distance > 0.0 && distance <= NUDGE_RADIUS {
                    Err(ComputerUseError::Nudge { distance })
                } else {
                    Ok(())
                }
            }
            None => Ok(()),
        }
    }

    /// Send events in order, checking the switch before each one. If the
    /// user turns Computer Use off mid-action, buttons and keys this action
    /// pressed are released so nothing is left held down.
    fn inject(&self, events: &[InputEvent]) -> Result<(), ComputerUseError> {
        let mut held: Vec<InputEvent> = Vec::new();
        for event in events {
            if !self.enabled() {
                self.release(&held);
                return Err(ComputerUseError::Stopped);
            }
            match event {
                InputEvent::Pause(d) => {
                    if self.timing.sleeps {
                        std::thread::sleep(*d);
                    }
                    continue;
                }
                InputEvent::Button { button, down } => {
                    let up = InputEvent::Button {
                        button: *button,
                        down: false,
                    };
                    held.retain(|h| *h != up);
                    if *down {
                        held.push(up);
                    }
                }
                InputEvent::Key { key, down } => {
                    let up = InputEvent::Key {
                        key: *key,
                        down: false,
                    };
                    held.retain(|h| *h != up);
                    if *down {
                        held.push(up);
                    }
                }
                _ => {}
            }
            if let Err(error) = self.desktop.send(event) {
                self.release(&held);
                return Err(platform(error));
            }
        }
        Ok(())
    }

    fn release(&self, held: &[InputEvent]) {
        for up in held.iter().rev() {
            let _ = self.desktop.send(up);
        }
    }

    /// Sleep in short slices so turning the switch off cuts a wait short.
    fn sleep(&self, total: Duration) -> Result<(), ComputerUseError> {
        if !self.timing.sleeps {
            return Ok(());
        }
        let until = Instant::now() + total;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            if !self.enabled() {
                return Err(ComputerUseError::Stopped);
            }
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
        Ok(())
    }

    /// Capture the whole display until two looks agree (or time runs out),
    /// make it the frame, and compare it with the previous whole-screen look.
    fn look(
        &self,
        action: Option<String>,
        clicked: Option<ScreenPoint>,
    ) -> Result<Observation, ComputerUseError> {
        let display = self.desktop.display().map_err(platform)?;
        let started = Instant::now();
        let mut pixels = self.desktop.capture(display).map_err(platform)?;
        let mut print = pixels::fingerprint(&pixels);
        while started.elapsed() < self.timing.settle_max {
            self.sleep(self.timing.settle_interval)?;
            let next = self.desktop.capture(display).map_err(platform)?;
            let next_print = pixels::fingerprint(&next);
            let settled = pixels::changed_fraction(&print, &next_print) < CHANGE_THRESHOLD;
            pixels = next;
            print = next_print;
            if settled {
                break;
            }
        }
        if !self.enabled() {
            return Err(ComputerUseError::Stopped);
        }
        let mut state = self.state.lock().unwrap();
        state.next_id += 1;
        let frame = Frame::screen(state.next_id, display);
        let image = pixels::resample(&pixels, frame.width, frame.height);
        let png = pixels::encode_png(&image).map_err(platform)?;
        let changed_fraction = action.as_ref().and_then(|_| {
            state
                .screen_print
                .as_ref()
                .map(|before| pixels::changed_fraction(before, &print))
        });
        let changed = changed_fraction.map(|f| f >= CHANGE_THRESHOLD);
        state.frame = Some(frame);
        state.screen_print = Some(print);
        match (changed, clicked) {
            (Some(false), Some(at)) => state.miss = Some(Miss { at }),
            (Some(true), _) | (_, Some(_)) => state.miss = None,
            _ => {}
        }
        let note = match changed {
            None => format!(
                "Screenshot {} of the primary display, {}x{} (screen {}x{}). Coordinates in the \
                 next action are pixels of this image.",
                frame.id, frame.width, frame.height, display.width, display.height
            ),
            Some(true) => "The screen changed after this action. A change shows something \
                 happened; it does not prove this action caused it, so check that it is the \
                 result you expected."
                .to_string(),
            Some(false) => "The screen did not visibly change. That alone is not a failure: \
                 the system cannot confirm an injected event was delivered. If a launch, \
                 navigation or dialog should have opened, wait and look again before retrying \
                 or trying another route. For a small target, zoom in before clicking again."
                .to_string(),
        };
        Ok(Observation {
            frame,
            png,
            action,
            changed_fraction,
            note,
        })
    }

    fn zoom(
        &self,
        current: &Frame,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        summary: String,
    ) -> Result<Observation, ComputerUseError> {
        let id = self.state.lock().unwrap().next_id + 1;
        let frame = current
            .zoom(id, x, y, width, height)
            .map_err(|e| ComputerUseError::Invalid(e.to_string()))?;
        let pixels = self.desktop.capture(frame.region).map_err(platform)?;
        let image = pixels::resample(&pixels, frame.width, frame.height);
        let png = pixels::encode_png(&image).map_err(platform)?;
        if !self.enabled() {
            return Err(ComputerUseError::Stopped);
        }
        let mut state = self.state.lock().unwrap();
        state.next_id = id;
        state.frame = Some(frame);
        // Aiming from a zoom is the sanctioned way to retry a miss.
        state.miss = None;
        let r = frame.region;
        Ok(Observation {
            frame,
            png,
            action: Some(summary),
            changed_fraction: None,
            note: format!(
                "Zoom {} shows screen pixels {}x{} at ({}, {}) magnified to {}x{}. Coordinates in \
                 the next action are pixels of this zoom image; after that action you get a full \
                 screenshot again.",
                frame.id, r.width, r.height, r.x, r.y, frame.width, frame.height
            ),
        })
    }
}
