//! Annotate (experimental): record the screen while talking and drawing on
//! it, then hand a session numbered keyframes and the narration.
//!
//! One shortcut does everything: tap it to start, hold it while recording to
//! draw (Shift held alone draws too), tap it again to stop. The recording is
//! built off the UI thread by `halterio-annotate` (keyframes with the ink,
//! a contact sheet, word-timed text from the dictation model), copied to the
//! clipboard, and the capsule at the top of the screen offers to add it to
//! the current session. Design: docs/design/annotate.md.
//!
//! Windows: the ink overlay (click-through, transparent, over the recorded
//! display) and the capsule are pop-ups left out of the recording.
mod capsule;
mod hotkey;
#[cfg(target_os = "macos")]
mod keycodes;
#[cfg(target_os = "linux")]
mod linux;
mod overlay;
mod page;
#[cfg(windows)]
mod windows_hotkey;
// Pure, so its tests run everywhere.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
mod windows_keys;
#[cfg(windows)]
mod windows_native;

#[cfg(target_os = "linux")]
pub use linux::request_running;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{
    App, AppContext, Bounds, ClipboardItem, Context, Entity, Global, SharedString, Task,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, point, px,
    size,
};
use halterio_annotate as core;

pub(crate) use page::AnnotatePage;

/// Annotate's saved choices (`annotate` in `ui-settings.json`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AnnotateSettings {
    pub enabled: bool,
    /// A [`SHORTCUTS`] combo.
    pub shortcut: String,
    /// Shift held alone draws, as well as the held shortcut.
    pub shift_draws: bool,
    /// Record and transcribe narration.
    pub narrate: bool,
    /// Days annotations are kept; 0 keeps them.
    pub keep_days: u32,
}

impl Default for AnnotateSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            shortcut: SHORTCUTS[0].0.to_owned(),
            shift_draws: true,
            narrate: true,
            keep_days: 7,
        }
    }
}

/// The shortcuts offered, with their macOS names (Windows spells them out,
/// [`shortcut_label`]). A single key one hand holds while the other moves
/// the pointer. ⌥⇧S is Scrawl's and Hex's; F-keys need fn on most Mac
/// keyboards.
pub(crate) const SHORTCUTS: [(&str, &str); 4] = [
    ("alt-shift-s", "⌥⇧S"),
    ("ctrl-alt-s", "⌃⌥S"),
    ("f9", "F9"),
    ("f8", "F8"),
];
pub(crate) const KEEP: [(u32, &str); 3] = [(7, "7 days"), (30, "30 days"), (0, "Forever")];

/// Released sooner than this, a press is a tap (start or stop); held
/// longer, it was drawing.
const TAP: Duration = Duration::from_millis(250);
/// Recordings stop by themselves after this long.
pub(crate) const MAX_SECONDS: u64 = 300;
/// The capsule closes by itself this long after an annotation is ready.
const READY_FOR: Duration = Duration::from_secs(60);
const FAILED_FOR: Duration = Duration::from_secs(10);

pub(crate) const SCREEN_RECORDING_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

pub(crate) fn supported() -> bool {
    cfg!(any(target_os = "macos", windows, target_os = "linux"))
}

pub(crate) fn shortcut_label(combo: &str) -> String {
    let (combo, label) = SHORTCUTS
        .iter()
        .find(|(c, _)| *c == combo)
        .unwrap_or(&SHORTCUTS[0]);
    if cfg!(any(windows, target_os = "linux")) {
        windows_keys::label(combo)
    } else {
        (*label).to_owned()
    }
}

/// Shift's name in Settings.
pub(crate) fn shift_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "⇧"
    } else {
        "Shift"
    }
}

struct AnnotateGlobal {
    controller: Entity<Controller>,
    page: Option<Entity<AnnotatePage>>,
}
impl Global for AnnotateGlobal {}

/// Folder the annotations are kept in.
fn root(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("annotations")
}

/// Starts listening for the shortcut. Once, at launch, after settings.
pub(crate) fn init(data_dir: PathBuf, cx: &mut App) {
    let controller = controller_with(root(&data_dir), cx);
    if !supported() {
        return;
    }
    #[cfg(target_os = "linux")]
    linux::serve(data_dir.clone());
    if let Some(mut keys) = hotkey::start() {
        let weak = controller.downgrade();
        cx.spawn(async move |cx| {
            while let Some(key) = keys.next().await {
                if weak.update(cx, |c, cx| c.key(key, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }
    apply_settings(cx);
    let keep = keep_for(crate::settings::current(cx).annotate.keep_days);
    let root = root(&data_dir);
    cx.background_executor()
        .spawn(async move {
            core::bundle::clean(&root, keep);
        })
        .detach();
}

fn controller_with(root: PathBuf, cx: &mut App) -> Entity<Controller> {
    if let Some(global) = cx.try_global::<AnnotateGlobal>() {
        return global.controller.clone();
    }
    let model_dir = crate::dictation::directory(cx);
    let controller = cx.new(|_| Controller::new(root, model_dir));
    cx.set_global(AnnotateGlobal {
        controller: controller.clone(),
        page: None,
    });
    controller
}

/// Settings → Annotate, made on first visit.
pub(crate) fn page(cx: &mut App) -> Entity<AnnotatePage> {
    controller(cx);
    if let Some(page) = cx.global::<AnnotateGlobal>().page.clone() {
        return page;
    }
    let page = cx.new(AnnotatePage::new);
    cx.global_mut::<AnnotateGlobal>().page = Some(page.clone());
    page
}

pub(crate) fn controller(cx: &mut App) -> Entity<Controller> {
    if let Some(global) = cx.try_global::<AnnotateGlobal>() {
        return global.controller.clone();
    }
    let root = crate::settings::data_dir(cx)
        .unwrap_or_else(|| std::env::temp_dir().join("halterio-annotate"))
        .join("annotations");
    controller_with(root, cx)
}

/// Why narration won't be transcribed, when narration is on but Dictation
/// isn't ready: the model isn't downloaded, or Dictation is off.
pub(crate) fn transcription_missing(cx: &App) -> Option<String> {
    if !crate::settings::current(cx).annotate.narrate || crate::dictation::enabled(cx) {
        return None;
    }
    Some(if crate::dictation::model_downloaded(cx) {
        "Dictation is off in Voice, so your narration won’t be transcribed".to_owned()
    } else {
        format!(
            "Narration needs the Voice dictation model ({:.0} MB); until then it won’t be transcribed",
            halterio_voice::download_size() as f64 / 1e6
        )
    })
}

/// A toast saying narration won't be transcribed, with a way to Voice.
pub(crate) fn warn_if_untranscribed(cx: &mut App) {
    if let Some(why) = transcription_missing(cx) {
        crate::toast::show_with_action(
            cx,
            crate::toast::ToastKind::Info,
            why,
            "Open Voice",
            |_, cx| open_voice_settings(cx),
        );
    }
}

/// Settings → Voice in the main window, where the model is downloaded and
/// Dictation turned on.
pub(crate) fn open_voice_settings(cx: &mut App) {
    // Deferred: callers may be inside the main window's own update.
    cx.defer(|cx| {
        crate::activate_main_window(cx);
        let shell = cx
            .windows()
            .into_iter()
            .find_map(|handle| handle.downcast::<crate::shell::Shell>());
        if let Some(shell) = shell {
            let _ = shell.update(cx, |shell, window, cx| {
                window.activate_window();
                shell.open_settings(crate::shell::SettingsSection::Voice, cx);
            });
        }
    });
}

fn keep_for(days: u32) -> Option<Duration> {
    (days > 0).then(|| Duration::from_secs(days as u64 * 86_400))
}

/// Registers (or releases) the shortcut for the saved settings, and stops a
/// recording when Annotate was turned off.
pub(crate) fn apply_settings(cx: &mut App) {
    let settings = crate::settings::current(cx).annotate;
    let combo = settings
        .enabled
        .then(|| hotkey::Combo::parse(&settings.shortcut))
        .flatten();
    let registered = hotkey::register(combo.as_ref());
    let controller = controller(cx);
    controller.update(cx, |c, cx| {
        c.shortcut_ready = !settings.enabled || registered;
        if !settings.enabled {
            c.cancel(cx);
        }
        cx.notify();
    });
}

#[derive(Debug, Clone)]
pub(crate) enum Phase {
    Idle,
    Starting,
    Recording,
    Building,
    Ready(Arc<core::Bundle>),
    /// Screen Recording isn't allowed yet; the capsule links to the setting.
    NeedsScreenRecording,
    Failed(SharedString),
}

pub(crate) struct Controller {
    root: PathBuf,
    model_dir: PathBuf,
    pub(crate) phase: Phase,
    /// The shortcut is registered (false: another app holds it).
    pub(crate) shortcut_ready: bool,
    recorder: Option<core::Recorder>,
    pub(crate) started: Option<Instant>,
    display: Option<core::Display>,
    overlay: Option<WindowHandle<overlay::InkOverlay>>,
    capsule: Option<WindowHandle<capsule::Capsule>>,
    capsule_opening: bool,
    capsule_id: Option<u32>,
    key_down: Option<Instant>,
    /// The press now held is the one that started the recording.
    press_started: bool,
    /// This recording's narration won't be transcribed (no model or
    /// Dictation off); the capsule says so.
    pub(crate) untranscribed: bool,
    /// Smoothed microphone level for the capsule's meter.
    pub(crate) level: f32,
    /// Draw is on in the capsule (Linux Wayland).
    pub(crate) pen_toggled: bool,
    task: Option<Task<()>>,
    tick: Option<Task<()>>,
    close_later: Option<Task<()>>,
}

impl Controller {
    fn new(root: PathBuf, model_dir: PathBuf) -> Self {
        Self {
            root,
            model_dir,
            phase: Phase::Idle,
            shortcut_ready: true,
            recorder: None,
            started: None,
            display: None,
            overlay: None,
            capsule: None,
            capsule_opening: false,
            capsule_id: None,
            key_down: None,
            press_started: false,
            untranscribed: false,
            level: 0.0,
            pen_toggled: false,
            task: None,
            tick: None,
            close_later: None,
        }
    }

    pub(crate) fn root(&self) -> &std::path::Path {
        &self.root
    }

    fn key(&mut self, key: hotkey::Key, cx: &mut Context<Self>) {
        let now = Instant::now();
        match key {
            hotkey::Key::Down => {
                if self.key_down.is_some() {
                    return; // key repeat
                }
                self.key_down = Some(now);
                match self.phase {
                    Phase::Idle
                    | Phase::Ready(_)
                    | Phase::NeedsScreenRecording
                    | Phase::Failed(_) => {
                        self.press_started = true;
                        self.start(cx);
                    }
                    Phase::Recording => {
                        self.press_started = false;
                        self.set_pen(true, cx);
                    }
                    Phase::Starting | Phase::Building => {}
                }
            }
            hotkey::Key::Up => {
                let held = self.key_down.take().map(|at| now.duration_since(at));
                self.set_pen(false, cx);
                if matches!(self.phase, Phase::Recording)
                    && !self.press_started
                    && held.is_some_and(|held| held < TAP)
                {
                    self.finish(cx);
                }
                self.press_started = false;
            }
        }
    }

    /// Draws while the shortcut is held (or Draw is on).
    fn set_pen(&mut self, held: bool, cx: &mut Context<Self>) {
        let on = held || self.pen_toggled;
        if let Some(r) = &self.recorder {
            r.set_pen(on);
        }
        #[cfg(target_os = "linux")]
        linux::drawing(self.overlay, on && self.recorder.is_some(), cx);
        let _ = cx;
    }

    /// The capsule's Draw button.
    pub(crate) fn toggle_pen(&mut self, cx: &mut Context<Self>) {
        self.pen_toggled = !self.pen_toggled;
        self.set_pen(self.key_down.is_some(), cx);
        cx.notify();
    }

    /// Starts a recording on the display under the pointer.
    pub(crate) fn start(&mut self, cx: &mut Context<Self>) {
        let settings = crate::settings::current(cx);
        if !settings.annotate.enabled {
            return;
        }
        self.pen_toggled = false;
        #[cfg(target_os = "linux")]
        linux::refresh_displays(cx);
        let display = core::platform::display_at(core::platform::input().pointer);
        if let Err(why) = core::platform::availability() {
            self.display = display;
            if why == core::platform::Unavailable::ScreenRecording {
                core::platform::request_screen_recording();
                self.phase = Phase::NeedsScreenRecording;
                if let Some(display) = display {
                    self.open_capsule(display, cx);
                }
                self.close_after(FAILED_FOR, cx);
                cx.notify();
            } else {
                self.fail(why.to_string(), cx);
            }
            return;
        }
        let Some(display) = display else {
            self.fail("No display to record".into(), cx);
            return;
        };
        if settings.annotate.narrate {
            crate::dictation::request_microphone();
        }
        self.untranscribed = transcription_missing(cx).is_some();
        if self.untranscribed {
            // Seen when Halterio is in front; the capsule says it too.
            cx.defer(warn_if_untranscribed);
        }
        self.close_later = None;
        self.display = Some(display);
        self.phase = Phase::Starting;
        self.open_capsule(display, cx);
        let options = core::Options {
            work_dir: core::bundle::work_dir(&self.root, chrono::Local::now()),
            display: Some(display.id),
            microphone: settings.dictation_input.clone(),
            narrate: settings.annotate.narrate,
            max_seconds: MAX_SECONDS,
            shift_draws: settings.annotate.shift_draws,
        };
        self.task = Some(cx.spawn(async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move { core::Recorder::start(options) })
                .await;
            this.update(cx, |this, cx| match started {
                Ok(recorder) if matches!(this.phase, Phase::Starting) => {
                    this.recording(recorder, cx)
                }
                Ok(recorder) => {
                    cx.background_executor()
                        .spawn(async move { recorder.cancel() })
                        .detach();
                }
                Err(e)
                    if e.downcast_ref::<core::platform::Unavailable>()
                        == Some(&core::platform::Unavailable::ScreenRecording) =>
                {
                    this.phase = Phase::NeedsScreenRecording;
                    this.close_after(FAILED_FOR, cx);
                    cx.notify();
                }
                Err(e) => this.fail(crate::user_error::describe("start annotating", e), cx),
            })
            .ok();
        }));
        cx.notify();
    }

    fn recording(&mut self, recorder: core::Recorder, cx: &mut Context<Self>) {
        let display = recorder.display();
        self.overlay = overlay::open(display, recorder.ink(), cx);
        #[cfg(target_os = "linux")]
        if self.overlay.is_none() {
            linux::overlay_failed();
        }
        for id in [
            self.overlay.and_then(|w| window_number(w.into(), cx)),
            self.capsule_id,
        ]
        .into_iter()
        .flatten()
        {
            recorder.exclude_window(id);
        }
        self.recorder = Some(recorder);
        if self.key_down.is_some() {
            self.set_pen(true, cx);
        }
        self.phase = Phase::Recording;
        self.started = Some(Instant::now());
        self.level = 0.0;
        self.tick = Some(cx.spawn(async move |this, cx| {
            let mut seen = 0;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let go = this
                    .update(cx, |this, cx| this.tick(&mut seen, cx))
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
        }));
        cx.notify();
    }

    /// One frame while recording: redraw new ink, update the meter, stop at
    /// the limit.
    fn tick(&mut self, seen: &mut u64, cx: &mut Context<Self>) -> bool {
        let Some(recorder) = &self.recorder else {
            return false;
        };
        let version = recorder.ink().version();
        #[cfg(target_os = "linux")]
        linux::shape_ink(&recorder.ink());
        if version != *seen {
            *seen = version;
            if let Some(overlay) = self.overlay {
                let _ = overlay.update(cx, |_, _, cx| cx.notify());
            }
        }
        self.level = recorder.take_level().max(self.level * 0.85);
        if recorder.reached_limit() || recorder.sample_error().is_some() {
            self.finish(cx);
            return false;
        }
        cx.notify();
        true
    }

    /// Stops recording and builds the annotation.
    pub(crate) fn finish(&mut self, cx: &mut Context<Self>) {
        let Some(recorder) = self.recorder.take() else {
            return;
        };
        self.tick = None;
        self.close_overlay(cx);
        self.phase = Phase::Building;
        let model_dir = self.model_dir.clone();
        let model_ready = crate::dictation::enabled(cx);
        let keep = keep_for(crate::settings::current(cx).annotate.keep_days);
        let root = self.root.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let built = cx
                .background_executor()
                .spawn(async move {
                    let recording = recorder.finish();
                    let bundle = core::build(recording, |samples, rate| {
                        anyhow::ensure!(
                            model_ready,
                            "turn on Dictation in Settings → Voice to transcribe narration"
                        );
                        halterio_voice::transcribe_words(
                            model_dir,
                            samples,
                            rate,
                            Duration::from_secs(60),
                        )
                    });
                    core::bundle::clean(&root, keep);
                    bundle
                })
                .await;
            this.update(cx, |this, cx| match built {
                Ok(bundle) => this.ready(bundle, cx),
                Err(e) => this.fail(crate::user_error::describe("build the annotation", e), cx),
            })
            .ok();
        }));
        cx.notify();
    }

    fn ready(&mut self, bundle: core::Bundle, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(bundle.summary.clone()));
        self.phase = Phase::Ready(Arc::new(bundle));
        self.close_after(READY_FOR, cx);
        cx.notify();
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        tracing::warn!(%message, "Annotate failed");
        self.phase = Phase::Failed(message.into());
        if let Some(display) = self.display {
            self.open_capsule(display, cx);
        }
        self.close_after(FAILED_FOR, cx);
        cx.notify();
    }

    fn close_after(&mut self, after: Duration, cx: &mut Context<Self>) {
        self.close_later = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            this.update(cx, |this, cx| this.dismiss(cx)).ok();
        }));
    }

    /// Stops and discards a recording in progress.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.tick = None;
        self.task = None;
        if let Some(recorder) = self.recorder.take() {
            cx.background_executor()
                .spawn(async move { recorder.cancel() })
                .detach();
        }
        self.close_overlay(cx);
        self.close_capsule(cx);
    }

    /// Closes the capsule; a ready annotation stays on disk and on the
    /// clipboard. Not while recording or building.
    pub(crate) fn dismiss(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.phase,
            Phase::Starting | Phase::Recording | Phase::Building
        ) {
            return;
        }
        self.close_capsule(cx);
    }

    fn close_capsule(&mut self, cx: &mut Context<Self>) {
        self.close_later = None;
        self.phase = Phase::Idle;
        self.capsule_id = None;
        if let Some(capsule) = self.capsule.take() {
            // Deferred: the capsule's own buttons close it.
            cx.defer(move |cx| {
                let _ = capsule.update(cx, |_, window, _| window.remove_window());
            });
        }
        cx.notify();
    }

    pub(crate) fn open_privacy_settings(&mut self, cx: &mut Context<Self>) {
        cx.open_url(SCREEN_RECORDING_SETTINGS);
        self.dismiss(cx);
    }

    pub(crate) fn reveal(&mut self, cx: &mut Context<Self>) {
        if let Phase::Ready(bundle) = &self.phase {
            cx.reveal_path(&bundle.dir);
        }
    }

    /// Adds the keyframes and the narration to the current session's
    /// composer, bringing Halterio forward.
    pub(crate) fn send_to_chat(&mut self, cx: &mut Context<Self>) {
        let Phase::Ready(bundle) = self.phase.clone() else {
            return;
        };
        let frames = bundle.frames.clone();
        let prompt = bundle.prompt.clone();
        cx.defer(move |cx| deliver(frames, prompt, cx));
        self.dismiss(cx);
    }

    /// Opens the capsule once this update is over: its first render reads
    /// the controller.
    fn open_capsule(&mut self, display: core::Display, cx: &mut Context<Self>) {
        if self.capsule.is_some() || self.capsule_opening {
            return;
        }
        self.capsule_opening = true;
        let controller = cx.entity();
        cx.defer(move |cx| {
            let handle = capsule::open(display, controller.clone(), cx);
            let id = handle.and_then(|w| window_number(w.into(), cx));
            controller.update(cx, |c, cx| {
                c.capsule_opening = false;
                if matches!(c.phase, Phase::Idle) {
                    // Dismissed meanwhile.
                    if let Some(handle) = handle {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    }
                    return;
                }
                c.capsule = handle;
                c.capsule_id = id;
                if let (Some(recorder), Some(id)) = (&c.recorder, id) {
                    recorder.exclude_window(id);
                }
            });
        });
    }

    fn close_overlay(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "linux")]
        linux::overlay_closed();
        if let Some(overlay) = self.overlay.take() {
            cx.defer(move |cx| {
                let _ = overlay.update(cx, |_, window, _| window.remove_window());
            });
        }
    }
}

/// Options for Annotate's pop-up windows on `display`, at `bounds` in its
/// points.
fn popup_options(display: core::Display, bounds: Bounds<gpui::Pixels>) -> WindowOptions {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        // Windows: shown once placed in pixels (`windows_native.rs`).
        show: !cfg!(windows),
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: Some(gpui::DisplayId::new(display.id as u64)),
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("halterio".into()),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    let options = linux::popup_options(display, bounds, options);
    options
}

fn whole(display: core::Display) -> Bounds<gpui::Pixels> {
    Bounds {
        origin: point(px(0.0), px(0.0)),
        size: size(px(display.width), px(display.height)),
    }
}

fn window_number(handle: gpui::AnyWindowHandle, cx: &mut App) -> Option<u32> {
    handle
        .update(cx, |_, window, _| native::window_number(window))
        .ok()
        .flatten()
}

fn deliver(frames: Vec<PathBuf>, prompt: String, cx: &mut App) {
    crate::activate_main_window(cx);
    let shell = cx
        .window_stack()
        .unwrap_or_else(|| cx.windows())
        .into_iter()
        .find_map(|handle| handle.downcast::<crate::shell::Shell>());
    if let Some(shell) = shell {
        let _ = shell.update(cx, |shell, window, cx| {
            window.activate_window();
            shell.receive_annotation(frames, prompt, window, cx);
        });
    }
}

/// Settings → Annotate (on, as after turning it on) and the capsule in each
/// state, for `examples/annotate-fixture.rs`. Nothing records.
#[cfg(feature = "annotate-fixture")]
/// Each capsule comes with its window size.
#[allow(clippy::type_complexity)]
pub fn fixture(
    cx: &mut App,
) -> (
    gpui::AnyView,
    Vec<(gpui::AnyView, gpui::Size<gpui::Pixels>)>,
) {
    crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |s| {
        s.annotate.enabled = true
    });
    #[cfg(target_os = "linux")]
    if std::env::var_os("HALTERIO_ANNOTATE_WAYLAND").is_some() {
        linux::fixture_wayland();
    }
    let page = page(cx).into();
    let ready = core::Bundle {
        dir: PathBuf::from("/tmp/annotation"),
        frames: vec![PathBuf::new(); 4],
        contact_sheet: PathBuf::new(),
        summary: String::new(),
        prompt: String::new(),
        duration_ms: 42_000,
        note: None,
    };
    let phases = [
        (Phase::Recording, false),
        (Phase::Recording, true),
        (Phase::Building, false),
        (Phase::Ready(Arc::new(ready)), false),
        (Phase::NeedsScreenRecording, false),
        (
            Phase::Failed("Couldn’t build the annotation: the screen wasn’t recorded".into()),
            false,
        ),
    ];
    let capsules = phases
        .into_iter()
        .map(|(phase, untranscribed)| {
            let mut c = Controller::new(PathBuf::new(), PathBuf::new());
            c.phase = phase;
            c.untranscribed = untranscribed;
            c.started = Some(Instant::now() - Duration::from_secs(12));
            c.level = 0.08;
            let size = capsule::size_for(&c);
            let controller = cx.new(|_| c);
            let view: gpui::AnyView = cx
                .new(|cx| capsule::Capsule::new(controller, None, cx))
                .into();
            (view, size)
        })
        .collect();
    (page, capsules)
}

/// Native window settings GPUI doesn't offer.
mod native {
    #[cfg(target_os = "macos")]
    fn ns_window(window: &gpui::Window) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return None;
        };
        let view = unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
        view.window()
    }

    #[cfg(target_os = "linux")]
    pub(super) use super::linux::{
        Handle, cover_screen, fit_top_center, handle, no_shadow, pass_through, show_top_center,
        window_number,
    };
    #[cfg(windows)]
    pub(super) use super::windows_native::{
        Handle, cover_screen, fit_top_center, handle, no_shadow, pass_through, show_top_center,
        window_number,
    };

    /// The window's CGWindowID, to leave it out of the recording.
    #[cfg(not(any(windows, target_os = "linux")))]
    pub(super) fn window_number(window: &gpui::Window) -> Option<u32> {
        #[cfg(target_os = "macos")]
        {
            let number = ns_window(window)?.windowNumber();
            u32::try_from(number).ok().filter(|n| *n > 0)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = window;
            None
        }
    }

    /// Covers the window's whole screen, menu bar included (macOS keeps a
    /// titled window below it), and returns where the window's top-left
    /// ended up on that screen, in points, for drawing in screen space.
    #[cfg(not(any(windows, target_os = "linux")))]
    pub(super) fn cover_screen(
        window: &gpui::Window,
        _display: super::core::Display,
        _cx: &mut gpui::App,
    ) -> (f32, f32) {
        #[cfg(target_os = "macos")]
        if let Some(ns) = ns_window(window) {
            if let Some(screen) = ns.screen() {
                ns.setFrame_display(screen.frame(), true);
            }
            let frame = ns.frame();
            if let Some(screen) = ns.screen() {
                let screen = screen.frame();
                return (
                    (frame.origin.x - screen.origin.x) as f32,
                    ((screen.origin.y + screen.size.height) - (frame.origin.y + frame.size.height))
                        as f32,
                );
            }
        }
        let _ = window;
        (0.0, 0.0)
    }

    /// GPUI already put the capsule there (Windows places it itself).
    #[cfg(not(any(windows, target_os = "linux")))]
    pub(super) fn show_top_center(
        _window: &gpui::Window,
        _display: super::core::Display,
        _width: f32,
        _height: f32,
        _top: f32,
        _cx: &mut gpui::App,
    ) {
    }

    /// No native shadow (the window is shaped by its content, not its frame).
    #[cfg(not(any(windows, target_os = "linux")))]
    pub(super) fn no_shadow(window: &gpui::Window) {
        #[cfg(target_os = "macos")]
        if let Some(ns) = ns_window(window) {
            ns.setHasShadow(false);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = window;
    }

    /// A window's native handle, kept to resize it later.
    #[cfg(target_os = "macos")]
    pub(super) type Handle = objc2::rc::Retained<objc2_app_kit::NSWindow>;
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    pub(super) type Handle = ();

    #[cfg(not(any(windows, target_os = "linux")))]
    pub(super) fn handle(window: &gpui::Window) -> Option<Handle> {
        #[cfg(target_os = "macos")]
        {
            ns_window(window)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = window;
            None
        }
    }

    /// Resizes the window to `width` x `height` points, keeping its top
    /// centred on its screen. Call it outside any GPUI update (from a
    /// spawned task): the resize reports back to GPUI synchronously, and
    /// GPUI drops a report that arrives while it's busy, which leaves the
    /// content laid out at the old size.
    #[cfg(not(any(windows, target_os = "linux")))]
    pub(super) fn fit_top_center(handle: &Handle, width: f32, height: f32) {
        #[cfg(target_os = "macos")]
        {
            let frame = handle.frame();
            let Some(screen) = handle.screen() else {
                return;
            };
            let screen = screen.frame();
            let top = frame.origin.y + frame.size.height;
            let mut next = frame;
            next.size.width = width as f64;
            next.size.height = height as f64;
            next.origin.x = screen.origin.x + (screen.size.width - width as f64) / 2.0;
            next.origin.y = top - height as f64;
            handle.setFrame_display(next, true);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (handle, width, height);
    }

    /// Clicks go through to the apps below; no shadow.
    #[cfg(not(any(windows, target_os = "linux")))]
    pub(super) fn pass_through(window: &gpui::Window) {
        #[cfg(target_os = "macos")]
        if let Some(ns) = ns_window(window) {
            ns.setIgnoresMouseEvents(true);
            ns.setHasShadow(false);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = window;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_offered_shortcut_registers() {
        for (combo, label) in SHORTCUTS {
            assert!(hotkey::Combo::parse(combo).is_some(), "{combo}");
            if cfg!(target_os = "macos") {
                assert_eq!(shortcut_label(combo), label);
            }
        }
        assert_eq!(shortcut_label("nonsense"), shortcut_label("alt-shift-s"));
    }

    #[gpui::test]
    fn narration_without_dictation_says_why_it_wont_be_transcribed(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
            // Narration is on by default; the model isn't downloaded.
            let why = transcription_missing(cx).expect("a warning");
            assert!(why.contains("670 MB"), "{why}");
            crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |s| {
                s.annotate.narrate = false
            });
            assert_eq!(transcription_missing(cx), None);
        });
    }

    #[test]
    fn settings_default_off_with_a_week_of_history() {
        let s = AnnotateSettings::default();
        assert!(!s.enabled && s.narrate && s.shift_draws);
        assert_eq!(s.keep_days, 7);
        assert_eq!(keep_for(0), None);
        let parsed: AnnotateSettings = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert!(parsed.enabled);
        assert_eq!(parsed.shortcut, "alt-shift-s");
    }
}
