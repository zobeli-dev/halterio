use std::sync::atomic::AtomicU32;
use std::sync::mpsc;

use super::geometry::{MAX_IMAGE_HEIGHT, MAX_IMAGE_WIDTH, normalized_absolute};
use super::*;

const DISPLAY: ScreenRect = ScreenRect {
    x: 0,
    y: 0,
    width: 2560,
    height: 1440,
};

/// A display whose pixels change only when a test says so, recording every
/// event it is sent.
#[derive(Default)]
struct Fake {
    events: Mutex<Vec<InputEvent>>,
    /// Bumped by `change_on_click`; the capture's colour follows it.
    generation: AtomicU32,
    change_on_click: AtomicBool,
    /// While set, `capture` blocks until the test releases it.
    gate: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
    /// The app under every point, and the focused app.
    under: Mutex<Option<TargetApp>>,
    focused: Mutex<Option<TargetApp>>,
    secure: AtomicBool,
    /// While set, capture fails as if this permission were not granted.
    missing: Mutex<Option<PermissionKind>>,
}

impl Desktop for Arc<Fake> {
    fn display(&self) -> anyhow::Result<ScreenRect> {
        Ok(DISPLAY)
    }

    fn capture(&self, region: ScreenRect) -> anyhow::Result<Rgba> {
        if let Some(kind) = *self.missing.lock().unwrap() {
            return Err(MissingPermission(kind).into());
        }
        if let Some((entered, release)) = self.gate.lock().unwrap().take() {
            entered.send(()).unwrap();
            release.recv().unwrap();
        }
        let shade = (self.generation.load(Ordering::SeqCst) * 80 % 256) as u8;
        let mut data = Vec::with_capacity(region.width as usize * region.height as usize * 4);
        for y in 0..region.height {
            for x in 0..region.width {
                let gx = (region.x as u32 + x) % 256;
                let gy = (region.y as u32 + y) % 256;
                data.extend([gx as u8, gy as u8, shade, 255]);
            }
        }
        Rgba::new(region.width, region.height, data)
    }

    fn send(&self, event: &InputEvent) -> anyhow::Result<()> {
        assert!(!matches!(event, InputEvent::Pause(_)));
        if matches!(event, InputEvent::Button { down: false, .. })
            && self.change_on_click.load(Ordering::SeqCst)
        {
            self.generation.fetch_add(1, Ordering::SeqCst);
        }
        self.events.lock().unwrap().push(event.clone());
        Ok(())
    }

    fn permissions(&self) -> Vec<Permission> {
        let missing = *self.missing.lock().unwrap();
        [
            PermissionKind::ScreenRecording,
            PermissionKind::Accessibility,
        ]
        .into_iter()
        .map(|kind| Permission {
            kind,
            granted: missing != Some(kind),
        })
        .collect()
    }

    fn target(&self, at: Option<ScreenPoint>) -> Option<TargetApp> {
        match at {
            Some(_) => self.under.lock().unwrap().clone(),
            None => self.focused.lock().unwrap().clone(),
        }
    }

    fn secure_input(&self) -> bool {
        self.secure.load(Ordering::SeqCst)
    }
}

fn app(name: &str, id: &str) -> Option<TargetApp> {
    Some(TargetApp {
        name: name.into(),
        id: Some(id.into()),
        own: false,
    })
}

fn halterio() -> Option<TargetApp> {
    Some(TargetApp {
        name: "Halterio".into(),
        id: Some("dev.halterio.app".into()),
        own: true,
    })
}

impl Fake {
    fn take(&self) -> Vec<InputEvent> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

fn rig() -> (Arc<Fake>, Arc<ComputerUse>) {
    let fake = Arc::new(Fake::default());
    let cu = Arc::new(ComputerUse::new(Box::new(fake.clone()), Timing::instant()));
    cu.set_enabled(true).unwrap();
    (fake, cu)
}

fn request(value: serde_json::Value) -> ActionRequest {
    serde_json::from_value(value).unwrap()
}

fn click(x: f64, y: f64) -> ActionRequest {
    request(serde_json::json!({"action": "click", "x": x, "y": y}))
}

fn moves(events: &[InputEvent]) -> Vec<ScreenPoint> {
    events
        .iter()
        .filter_map(|e| match e {
            InputEvent::MoveTo(p) => Some(*p),
            _ => None,
        })
        .collect()
}

// ---- coordinate mapping -----------------------------------------------------

#[test]
fn screen_frames_fit_the_box_and_map_back_to_screen_pixels() {
    let frame = Frame::screen(1, DISPLAY);
    assert_eq!((frame.width, frame.height), (1280, 720));
    assert!(frame.width <= MAX_IMAGE_WIDTH && frame.height <= MAX_IMAGE_HEIGHT);
    // Each image pixel covers 2x2 screen pixels; the centre is taken.
    assert_eq!(
        frame.to_screen(0.0, 0.0).unwrap(),
        ScreenPoint { x: 1, y: 1 }
    );
    assert_eq!(
        frame.to_screen(640.0, 360.0).unwrap(),
        ScreenPoint { x: 1281, y: 721 }
    );
    assert_eq!(
        frame.to_screen(1279.0, 719.0).unwrap(),
        ScreenPoint { x: 2559, y: 1439 }
    );
    for (x, y) in [(1280.0, 0.0), (0.0, 720.0), (-1.0, 5.0), (f64::NAN, 1.0)] {
        assert!(frame.to_screen(x, y).is_err(), "({x}, {y}) is outside");
    }
}

#[test]
fn a_display_that_fits_is_shown_one_to_one() {
    let small = ScreenRect {
        x: 0,
        y: 0,
        width: 1280,
        height: 800,
    };
    let frame = Frame::screen(1, small);
    assert_eq!((frame.width, frame.height), (1280, 800));
    assert_eq!(
        frame.to_screen(17.0, 433.0).unwrap(),
        ScreenPoint { x: 17, y: 433 }
    );
    // Odd scales: 1920x1080 → 1280x720 (1.5 screen px per image px).
    let hd = Frame::screen(
        2,
        ScreenRect {
            width: 1920,
            height: 1080,
            ..small
        },
    );
    assert_eq!((hd.width, hd.height), (1280, 720));
    assert_eq!(hd.to_screen(1.0, 1.0).unwrap(), ScreenPoint { x: 2, y: 2 });
    assert_eq!(
        hd.to_screen(1279.0, 719.0).unwrap(),
        ScreenPoint { x: 1919, y: 1079 }
    );
}

#[test]
fn absolute_input_coordinates_land_on_the_intended_pixel() {
    for extent in [800u32, 1080, 1366, 1440, 1920, 2160, 2560, 3840, 7680] {
        for p in [
            0,
            1,
            extent as i32 / 3,
            extent as i32 / 2,
            extent as i32 - 2,
            extent as i32 - 1,
        ] {
            let n = normalized_absolute(p, extent);
            assert!((0..=65535).contains(&n));
            // Windows: pixel = n * extent / 65536, floored.
            assert_eq!(
                (n as i64 * extent as i64 / 65536) as i32,
                p,
                "extent {extent}"
            );
        }
    }
}

// ---- zoom remapping ---------------------------------------------------------

#[test]
fn zoom_regions_are_given_in_frame_pixels_and_aim_in_zoom_pixels() {
    let screen = Frame::screen(1, DISPLAY);
    // 64x40 image pixels at (100, 50) = 128x80 screen pixels at (200, 100).
    let zoom = screen.zoom(2, 100.0, 50.0, 64.0, 40.0).unwrap();
    assert_eq!(zoom.kind, FrameKind::Zoom);
    assert_eq!(
        zoom.region,
        ScreenRect {
            x: 200,
            y: 100,
            width: 128,
            height: 80
        }
    );
    // Magnified 8x (the cap) to 1024x640.
    assert_eq!((zoom.width, zoom.height), (1024, 640));
    assert_eq!(
        zoom.to_screen(0.0, 0.0).unwrap(),
        ScreenPoint { x: 200, y: 100 }
    );
    assert_eq!(
        zoom.to_screen(1023.0, 639.0).unwrap(),
        ScreenPoint { x: 327, y: 179 }
    );
    // A checkbox 8 zoom pixels wide is one screen pixel: addressable now.
    assert_eq!(
        zoom.to_screen(84.0, 4.0).unwrap(),
        ScreenPoint { x: 210, y: 100 }
    );

    // Zooming into a zoom composes.
    let deeper = zoom.zoom(3, 512.0, 320.0, 256.0, 160.0).unwrap();
    assert_eq!(
        deeper.region,
        ScreenRect {
            x: 264,
            y: 140,
            width: 32,
            height: 20
        }
    );
}

#[test]
fn zooms_clip_to_the_frame_and_grow_to_a_minimum() {
    let screen = Frame::screen(1, DISPLAY);
    let edge = screen.zoom(2, 1270.0, 710.0, 100.0, 100.0).unwrap();
    assert_eq!(edge.region.x + edge.region.width as i32, 2560);
    assert_eq!(edge.region.y + edge.region.height as i32, 1440);
    let tiny = screen.zoom(3, 0.0, 0.0, 1.0, 1.0).unwrap();
    assert_eq!((tiny.region.width, tiny.region.height), (16, 16));
    assert_eq!((tiny.region.x, tiny.region.y), (0, 0));
    assert!(screen.zoom(4, 1300.0, 10.0, 10.0, 10.0).is_err());
    assert!(screen.zoom(5, 10.0, 10.0, 0.0, 10.0).is_err());
}

#[test]
fn the_action_after_a_zoom_uses_zoom_pixels_then_frames_reset() {
    let (fake, cu) = rig();
    cu.screenshot("chat").unwrap();
    let zoomed = cu
        .act(
            "chat",
            request(
                serde_json::json!({"action": "zoom", "x": 100, "y": 50, "width": 64, "height": 40}),
            ),
            None,
        )
        .unwrap();
    assert_eq!(zoomed.frame.kind, FrameKind::Zoom);
    assert_eq!((zoomed.frame.width, zoomed.frame.height), (1024, 640));
    assert!(fake.take().is_empty(), "a zoom only looks");

    let after = cu
        .act("chat", click(84.0, 4.0), Some(zoomed.frame.id))
        .unwrap();
    assert_eq!(moves(&fake.take()), vec![ScreenPoint { x: 210, y: 100 }]);
    // The look after the click is a whole screenshot again.
    assert_eq!(after.frame.kind, FrameKind::Screen);
    cu.act("chat", click(84.0, 4.0), None).unwrap();
    assert_eq!(moves(&fake.take()), vec![ScreenPoint { x: 169, y: 9 }]);
}

// ---- one action at a time ---------------------------------------------------

#[test]
fn one_request_is_one_action() {
    let refused = |value: serde_json::Value| {
        let error = serde_json::from_value::<ActionRequest>(value.clone())
            .map_err(|e| e.to_string())
            .and_then(ActionRequest::parse)
            .unwrap_err();
        (value, error)
    };
    for (value, error) in [
        refused(serde_json::json!({"action": "click", "x": 1, "y": 1, "text": "hello"})),
        refused(serde_json::json!({"action": "type", "text": "hi", "keys": "enter"})),
        refused(serde_json::json!({"action": "key", "keys": "ctrl+s", "x": 3, "y": 4})),
    ] {
        assert!(error.contains("one action per call"), "{value}: {error}");
    }
    let (_, error) = refused(serde_json::json!({"actions": [{"action": "click", "x": 1, "y": 1}]}));
    assert!(error.contains("unknown field"), "{error}");
    let (_, error) = refused(serde_json::json!({"action": "click", "x": 1, "y": 1, "then": {}}));
    assert!(error.contains("unknown field"), "{error}");
}

#[test]
fn every_action_is_followed_by_a_fresh_look() {
    let (fake, cu) = rig();
    let first = cu.screenshot("chat").unwrap();
    let typed = cu
        .act(
            "chat",
            request(serde_json::json!({"action": "type", "text": "ok\n"})),
            Some(first.frame.id),
        )
        .unwrap();
    assert!(typed.frame.id > first.frame.id);
    assert_eq!(
        fake.take(),
        vec![
            InputEvent::Text('o'),
            InputEvent::Text('k'),
            InputEvent::Key {
                key: Key::Named(NamedKey::Enter),
                down: true
            },
            InputEvent::Key {
                key: Key::Named(NamedKey::Enter),
                down: false
            },
        ],
        "a newline is Enter"
    );
    // Coordinates from an older image are refused.
    let stale = cu
        .act("chat", click(5.0, 5.0), Some(first.frame.id))
        .unwrap_err();
    assert!(matches!(stale, ComputerUseError::StaleFrame { .. }));
    assert!(fake.take().is_empty());
}

#[test]
fn a_second_call_while_one_runs_is_refused() {
    let (fake, cu) = rig();
    cu.screenshot("chat").unwrap();
    let (entered_tx, entered) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    *fake.gate.lock().unwrap() = Some((entered_tx, release_rx));
    let running = {
        let cu = cu.clone();
        std::thread::spawn(move || cu.act("chat", click(10.0, 10.0), None))
    };
    entered.recv().unwrap();
    assert_eq!(
        cu.act("chat", click(20.0, 20.0), None).unwrap_err(),
        ComputerUseError::Busy
    );
    assert_eq!(cu.screenshot("chat").unwrap_err(), ComputerUseError::Busy);
    assert!(cu.view().busy);
    release.send(()).unwrap();
    running.join().unwrap().unwrap();
    // Only the first click reached the display.
    assert_eq!(moves(&fake.take()), vec![ScreenPoint { x: 21, y: 21 }]);
    assert!(!cu.view().busy);
}

#[test]
fn chords_hold_modifiers_around_the_key() {
    let (fake, cu) = rig();
    cu.screenshot("chat").unwrap();
    cu.act(
        "chat",
        request(serde_json::json!({"action": "key", "keys": "Ctrl+Shift+S"})),
        None,
    )
    .unwrap();
    let key = |key, down| InputEvent::Key { key, down };
    assert_eq!(
        fake.take(),
        vec![
            key(Key::Modifier(Modifier::Ctrl), true),
            key(Key::Modifier(Modifier::Shift), true),
            key(Key::Char('s'), true),
            key(Key::Char('s'), false),
            key(Key::Modifier(Modifier::Shift), false),
            key(Key::Modifier(Modifier::Ctrl), false),
        ]
    );
}

// ---- the switch, looking first, nudges, ownership -----------------------------

#[test]
fn nothing_is_captured_or_sent_while_off_or_before_a_look() {
    let fake = Arc::new(Fake::default());
    let cu = ComputerUse::new(Box::new(fake.clone()), Timing::instant());
    assert!(!cu.enabled(), "off until the user turns it on");
    assert_eq!(
        cu.screenshot("chat").unwrap_err(),
        ComputerUseError::Disabled
    );
    assert_eq!(
        cu.act("chat", click(1.0, 1.0), None).unwrap_err(),
        ComputerUseError::Disabled
    );

    cu.set_enabled(true).unwrap();
    assert_eq!(
        cu.act("chat", click(1.0, 1.0), None).unwrap_err(),
        ComputerUseError::NoFrame
    );
    let typing = request(serde_json::json!({"action": "type", "text": "x"}));
    assert_eq!(
        cu.act("chat", typing, None).unwrap_err(),
        ComputerUseError::NoFrame
    );
    assert!(fake.take().is_empty());

    cu.screenshot("chat").unwrap();
    cu.set_enabled(false).unwrap();
    assert_eq!(
        cu.act("chat", click(1.0, 1.0), None).unwrap_err(),
        ComputerUseError::Disabled
    );
    // Back on, the old image is gone: look again first.
    cu.set_enabled(true).unwrap();
    assert_eq!(
        cu.act("chat", click(1.0, 1.0), None).unwrap_err(),
        ComputerUseError::NoFrame
    );
    assert!(fake.take().is_empty());
    assert!(cu.view().frame.is_none());
}

#[test]
fn a_missed_click_is_retried_from_a_zoom_not_by_nudging() {
    let (fake, cu) = rig();
    cu.screenshot("chat").unwrap();
    let missed = cu.act("chat", click(100.0, 100.0), None).unwrap();
    assert_eq!(missed.screen_changed(), Some(false));
    assert!(missed.note.contains("not a failure"), "{}", missed.note);
    let nudged = cu.act("chat", click(104.0, 102.0), None).unwrap_err();
    assert!(matches!(nudged, ComputerUseError::Nudge { .. }));
    // The same point again (after looking) and far-away targets are fine.
    cu.act("chat", click(100.0, 100.0), None).unwrap();
    cu.act("chat", click(600.0, 400.0), None).unwrap();
    cu.act("chat", click(100.0, 100.0), None).unwrap();
    let zoom =
        request(serde_json::json!({"action": "zoom", "x": 80, "y": 80, "width": 48, "height": 30}));
    cu.act("chat", zoom, None).unwrap();
    fake.take();
    fake.change_on_click.store(true, Ordering::SeqCst);
    let hit = cu.act("chat", click(200.0, 150.0), None).unwrap();
    assert_eq!(hit.screen_changed(), Some(true));
    assert!(hit.note.contains("does not prove"), "{}", hit.note);
    // After a visible change, nearby clicks are ordinary clicks again.
    cu.act("chat", click(104.0, 102.0), None).unwrap();
}

#[test]
fn turning_off_mid_action_stops_and_releases_held_input() {
    let fake = Arc::new(Fake::default());
    struct OffAfterPress(Arc<Fake>, Arc<AtomicBool>);
    impl Desktop for OffAfterPress {
        fn display(&self) -> anyhow::Result<ScreenRect> {
            self.0.display()
        }
        fn capture(&self, region: ScreenRect) -> anyhow::Result<Rgba> {
            self.0.capture(region)
        }
        fn send(&self, event: &InputEvent) -> anyhow::Result<()> {
            if matches!(event, InputEvent::Button { down: true, .. }) {
                self.1.store(true, Ordering::SeqCst);
            }
            self.0.send(event)
        }
    }
    let pressed = Arc::new(AtomicBool::new(false));
    let cu = Arc::new(ComputerUse::new(
        Box::new(OffAfterPress(fake.clone(), pressed.clone())),
        Timing::default(),
    ));
    cu.set_enabled(true).unwrap();
    cu.screenshot("chat").unwrap();
    fake.take();
    let switch = {
        let cu = cu.clone();
        std::thread::spawn(move || {
            while !pressed.load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
            cu.set_enabled(false).unwrap();
        })
    };
    let drag =
        request(serde_json::json!({"action": "drag", "x": 10, "y": 10, "to_x": 500, "to_y": 300}));
    assert_eq!(
        cu.act("chat", drag, None).unwrap_err(),
        ComputerUseError::Stopped
    );
    switch.join().unwrap();
    let events = fake.take();
    assert_eq!(
        events.last(),
        Some(&InputEvent::Button {
            button: MouseButton::Left,
            down: false
        }),
        "the held button is released: {events:?}"
    );
    assert!(
        moves(&events).len() < 13,
        "the drag stopped early: {events:?}"
    );
}

#[test]
fn one_agent_holds_the_display_at_a_time() {
    let (fake, cu) = rig();
    cu.screenshot("chat-a").unwrap();
    assert_eq!(
        cu.screenshot("chat-b").unwrap_err(),
        ComputerUseError::InUse("chat-a".into())
    );
    assert_eq!(cu.view().owner.as_deref(), Some("chat-a"));
    // Turning it off releases the display.
    cu.set_enabled(false).unwrap();
    cu.set_enabled(true).unwrap();
    cu.screenshot("chat-b").unwrap();
    assert!(fake.take().is_empty());
}

// ---- protected apps, secure input, permissions ------------------------------

#[test]
fn protected_apps_are_named_by_bundle_and_halterio_by_ownership() {
    let refused = |app: Option<TargetApp>| protected::refusal(&app.unwrap()).is_some();
    assert!(refused(app("Terminal", "com.apple.Terminal")));
    assert!(refused(app("iTerm", "com.googlecode.iterm2")));
    assert!(refused(app("1Password", "com.1password.1password")));
    assert!(refused(app("SecurityAgent", "com.apple.SecurityAgent")));
    assert!(refused(halterio()));
    assert!(!refused(app("Safari", "com.apple.Safari")));
    assert!(!refused(app("Notes", "com.apple.Notes")));
    let unbundled = TargetApp {
        name: "coreautha".into(),
        id: None,
        own: false,
    };
    assert!(protected::refusal(&unbundled).is_some());
}

#[test]
fn windows_apps_are_named_by_executable() {
    let refused = |name: &str, exe: &str| protected::refusal(&app(name, exe).unwrap()).is_some();
    assert!(refused("Windows Terminal", "WindowsTerminal.exe"));
    assert!(refused("Windows PowerShell", "powershell.exe"));
    assert!(refused("Windows Command Processor", "CMD.EXE"));
    assert!(refused("1Password", "1Password.exe"));
    assert!(refused(
        "Consent UI for administrative applications",
        "consent.exe"
    ));
    assert!(!refused("Notepad", "Notepad.exe"));
    assert!(!refused("Microsoft Edge", "msedge.exe"));
}

#[cfg(windows)]
#[test]
fn start_and_alt_tab_leave_halterio_on_windows() {
    let (fake, cu) = rig();
    cu.screenshot("chat").unwrap();
    *fake.focused.lock().unwrap() = halterio();
    let keys = |keys: &str| request(serde_json::json!({"action": "key", "keys": keys}));
    for allowed in ["win", "alt+tab", "alt+shift+tab", "win+tab"] {
        cu.act("chat", keys(allowed), None).unwrap();
    }
    for refused in ["alt+f4", "ctrl+tab", "win+r"] {
        let error = cu.act("chat", keys(refused), None).unwrap_err();
        assert!(
            matches!(error, ComputerUseError::Protected { .. }),
            "{refused}: {error:?}"
        );
    }
}

#[test]
fn pointer_input_never_reaches_a_protected_window() {
    let (fake, cu) = rig();
    cu.screenshot("chat").unwrap();
    *fake.under.lock().unwrap() = app("Terminal", "com.apple.Terminal");
    let scroll =
        request(serde_json::json!({"action": "scroll", "x": 50, "y": 50, "direction": "down"}));
    let drag =
        request(serde_json::json!({"action": "drag", "x": 10, "y": 10, "to_x": 500, "to_y": 300}));
    for refused in [click(100.0, 100.0), scroll, drag] {
        let error = cu.act("chat", refused, None).unwrap_err();
        assert!(
            matches!(&error, ComputerUseError::Protected { app, .. } if app == "Terminal"),
            "{error:?}"
        );
    }
    assert!(fake.take().is_empty(), "nothing was sent");
    // Hovering sends no input to the app.
    cu.act(
        "chat",
        request(serde_json::json!({"action": "move", "x": 5, "y": 5})),
        None,
    )
    .unwrap();
    *fake.under.lock().unwrap() = app("Safari", "com.apple.Safari");
    cu.act("chat", click(100.0, 100.0), None).unwrap();
    assert!(!fake.take().is_empty());
}

#[test]
fn keys_never_reach_halterio_except_system_chords() {
    let (fake, cu) = rig();
    cu.screenshot("chat").unwrap();
    *fake.focused.lock().unwrap() = halterio();
    let keys = |keys: &str| request(serde_json::json!({"action": "key", "keys": keys}));
    let typing = request(serde_json::json!({"action": "type", "text": "approve"}));
    for refused in [
        typing,
        keys("enter"),
        keys("cmd+s"),
        keys("cmd+shift+space"),
    ] {
        let error = cu.act("chat", refused, None).unwrap_err();
        assert!(
            matches!(error, ComputerUseError::Protected { .. }),
            "{error:?}"
        );
    }
    assert!(fake.take().is_empty(), "nothing was sent");
    // Spotlight and the app switcher are how an agent leaves Halterio.
    for allowed in ["cmd+space", "cmd+tab", "cmd+shift+tab"] {
        cu.act("chat", keys(allowed), None).unwrap();
    }
    assert!(!fake.take().is_empty());
}

#[test]
fn nothing_is_typed_into_a_secure_field() {
    let (fake, cu) = rig();
    cu.screenshot("chat").unwrap();
    fake.secure.store(true, Ordering::SeqCst);
    let typing = request(serde_json::json!({"action": "type", "text": "hunter2"}));
    assert_eq!(
        cu.act("chat", typing, None).unwrap_err(),
        ComputerUseError::SecureInput
    );
    assert!(fake.take().is_empty());
    // The pointer still works, e.g. to click away from the field.
    cu.act("chat", click(100.0, 100.0), None).unwrap();
}

#[test]
fn a_missing_os_permission_is_named_and_shown() {
    let (fake, cu) = rig();
    *fake.missing.lock().unwrap() = Some(PermissionKind::ScreenRecording);
    let error = cu.screenshot("chat").unwrap_err();
    assert_eq!(
        error,
        ComputerUseError::Permission(PermissionKind::ScreenRecording)
    );
    assert!(
        error
            .to_string()
            .contains("Screen & System Audio Recording"),
        "{error}"
    );
    let screen = cu
        .view()
        .permissions
        .into_iter()
        .find(|p| p.kind == PermissionKind::ScreenRecording)
        .unwrap();
    assert!(!screen.granted);
    *fake.missing.lock().unwrap() = None;
    cu.refresh_permissions();
    assert!(cu.view().permissions.iter().all(|p| p.granted));
    cu.screenshot("chat").unwrap();
}

// ---- app mode ----------------------------------------------------------------

mod app_mode {
    use super::super::apps::{
        AppActionRequest, AppDesktop, AppRef, AppSummary, Foreground, Handle, Node, Performed,
        Pointer, Snapshot, Step, render_tree,
    };
    use super::*;

    /// One app with a button, a password field and a text field; element
    /// handles are their indexes.
    #[derive(Default)]
    struct FakeApps {
        steps: Mutex<Vec<String>>,
        launched: Mutex<Vec<String>>,
        foreground: AtomicBool,
        /// Whether its windows take pointer input in the background.
        takes_pointer: AtomicBool,
        hidden: Mutex<bool>,
        /// Windows refuses to make a desktop.
        no_desktop: AtomicBool,
    }

    fn nodes() -> Vec<Node> {
        let node = |depth, role: &str, label: &str, secure| Node {
            depth,
            role: role.into(),
            label: label.into(),
            enabled: true,
            secure,
            ..Node::default()
        };
        vec![
            node(0, "window", "Notes", false),
            node(1, "button", "New Note", false),
            node(1, "secureTextField", "Password", true),
            node(1, "textField", "Search", false),
        ]
    }

    fn index(handle: &Handle) -> usize {
        *handle.downcast_ref::<usize>().unwrap()
    }

    impl AppDesktop for Arc<FakeApps> {
        fn list(&self) -> anyhow::Result<Vec<AppSummary>> {
            Ok(["Notes", "Terminal"]
                .iter()
                .map(|name| AppSummary {
                    app: open_ref(name),
                    windows: 1,
                    active: false,
                    hidden: false,
                })
                .collect())
        }

        fn open(&self, query: &str, allow: &dyn Fn(&TargetApp) -> bool) -> anyhow::Result<AppRef> {
            let app = open_ref(query);
            if allow(&app.target) {
                self.launched.lock().unwrap().push(query.to_string());
            }
            Ok(app)
        }

        fn snapshot(&self, _: &AppRef, _: Option<&str>) -> anyhow::Result<Snapshot> {
            let nodes = nodes();
            Ok(Snapshot {
                window_title: Some("Notes".into()),
                elements: (0..nodes.len()).map(|i| Arc::new(i) as Handle).collect(),
                nodes,
                omitted: 0,
                pixels: Rgba::new(40, 20, vec![200; 40 * 20 * 4]).map_err(|e| e.to_string()),
                window: None,
            })
        }

        fn capture(&self, _: &AppRef, _: &Snapshot) -> Option<Rgba> {
            None
        }

        fn hit(&self, _: &AppRef, _: &Snapshot, fx: f64, _: f64) -> anyhow::Result<Handle> {
            // The left half of the window is the button.
            Ok(Arc::new(if fx < 0.5 { 1usize } else { 3 }))
        }

        fn perform(&self, _: &AppRef, step: Step<'_>) -> anyhow::Result<Performed> {
            if self.foreground.load(Ordering::SeqCst) {
                return Err(Foreground("a canvas has no accessibility element".into()).into());
            }
            let line = match step {
                Step::Click { element, .. } => format!("click {}", index(element)),
                Step::SetValue { element, value } => format!("set {} {value}", index(element)),
                Step::Type { text } => format!("type {text}"),
                Step::Key { chord } => format!("key {}", chord.label),
                Step::Secondary { element, action } => format!("{action} {}", index(element)),
                Step::Scroll { element, .. } => format!("scroll {}", index(element)),
            };
            self.steps.lock().unwrap().push(line.clone());
            Ok(Performed {
                how: line,
                expand_menu: None,
            })
        }

        fn has_hidden_desktop(&self) -> bool {
            true
        }

        fn set_hidden_desktop(&self, on: bool) -> anyhow::Result<()> {
            anyhow::ensure!(!self.no_desktop.load(Ordering::SeqCst), "no more desktops");
            *self.hidden.lock().unwrap() = on;
            Ok(())
        }

        fn on_hidden_desktop(&self, _: &AppRef) -> Option<bool> {
            self.hidden.lock().unwrap().then_some(true)
        }

        fn pointer(
            &self,
            _: &AppRef,
            _: &Snapshot,
            input: &Pointer<'_>,
        ) -> Option<anyhow::Result<Performed>> {
            self.takes_pointer.load(Ordering::SeqCst).then(|| {
                let line = format!("pointer {input:?}");
                self.steps.lock().unwrap().push(line.clone());
                Ok(Performed {
                    how: line,
                    expand_menu: None,
                })
            })
        }
    }

    fn open_ref(name: &str) -> AppRef {
        let id = match name {
            "Terminal" => "com.apple.Terminal",
            _ => "com.apple.Notes",
        };
        AppRef {
            target: TargetApp {
                name: name.into(),
                id: Some(id.into()),
                own: false,
            },
            pid: if name == "Terminal" { 2 } else { 1 },
        }
    }

    fn rig() -> (Arc<FakeApps>, Arc<ComputerUse>) {
        let apps = Arc::new(FakeApps::default());
        let cu = ComputerUse::new(Box::new(Arc::new(Fake::default())), Timing::instant())
            .with_apps(Box::new(apps.clone()));
        let cu = Arc::new(cu);
        cu.set_enabled(true).unwrap();
        (apps, cu)
    }

    fn act(value: serde_json::Value) -> AppActionRequest {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn the_tree_is_numbered_and_hides_passwords() {
        let mut nodes = nodes();
        nodes[2].value = Some("hunter2".into());
        nodes[3].value = Some("groceries".into());
        nodes[3].focused = true;
        nodes[1].actions = vec!["showMenu".into()];
        let tree = render_tree(&nodes, 3);
        assert_eq!(
            tree,
            "0 window \"Notes\"\n\
             1   button \"New Note\" [showMenu]\n\
             2   secureTextField \"Password\" (password)\n\
             3   textField \"Search\" = \"groceries\" (focused)\n\
             … 3 more elements not listed; scroll or use a more specific part of the window\n"
        );
    }

    #[test]
    fn app_requests_take_one_action_with_the_fields_it_needs() {
        let parse = |v: serde_json::Value| act(v).parse();
        assert!(parse(serde_json::json!({"action": "click", "element_index": "7"})).is_ok());
        assert!(parse(serde_json::json!({"action": "click", "x": 3, "y": 4})).is_ok());
        assert!(parse(serde_json::json!({"action": "click"})).is_err());
        assert!(
            parse(serde_json::json!({"action": "click", "element_index": 1, "x": 3, "y": 4}))
                .is_err()
        );
        assert!(parse(serde_json::json!({"action": "set_value", "element_index": 1})).is_err());
        assert!(parse(serde_json::json!({"action": "press_key", "key": "cmd+s"})).is_ok());
        assert!(parse(serde_json::json!({"action": "drag"})).is_err());
        assert!(
            serde_json::from_value::<AppActionRequest>(
                serde_json::json!({"action": "click", "element_index": 1, "then": "type"})
            )
            .is_err(),
            "unknown fields are refused"
        );
    }

    #[test]
    fn an_app_is_looked_at_before_it_is_acted_on() {
        let (apps, cu) = rig();
        let click = || act(serde_json::json!({"action": "click", "element_index": 1}));
        let error = cu.app_act("chat", "Notes", click()).unwrap_err();
        assert!(matches!(error, ComputerUseError::Invalid(ref m) if m.contains("get_app_state")));
        let seen = cu.app_state("chat", "Notes").unwrap();
        assert!(seen.tree.contains("1   button \"New Note\""));
        assert_eq!(seen.image, Some((40, 20)));
        assert_eq!(cu.view().app.as_deref(), Some("Notes"));
        assert_eq!(cu.view().frame.unwrap().kind, FrameKind::App);
        let after = cu.app_act("chat", "Notes", click()).unwrap();
        assert_eq!(after.action.as_deref(), Some("click element 1 in Notes"));
        assert!(after.note.starts_with("click 1"), "{}", after.note);
        // A point in the image lands on the element under it.
        cu.app_act(
            "chat",
            "Notes",
            act(serde_json::json!({"action": "click", "x": 30, "y": 5})),
        )
        .unwrap();
        let missing = act(serde_json::json!({"action": "click", "element_index": 9}));
        assert!(matches!(
            cu.app_act("chat", "Notes", missing).unwrap_err(),
            ComputerUseError::Invalid(_)
        ));
        let outside = act(serde_json::json!({"action": "click", "x": 40, "y": 5}));
        assert!(cu.app_act("chat", "Notes", outside).is_err());
        assert_eq!(*apps.steps.lock().unwrap(), ["click 1", "click 3"]);
    }

    #[test]
    fn protected_apps_are_neither_opened_nor_operated() {
        let (apps, cu) = rig();
        let error = cu.app_state("chat", "Terminal").unwrap_err();
        assert!(
            matches!(error, ComputerUseError::Protected { .. }),
            "{error:?}"
        );
        assert!(
            apps.launched.lock().unwrap().is_empty(),
            "nothing was launched"
        );
        let listed = cu.list_apps("chat").unwrap();
        assert!(
            listed.contains("Terminal (com.apple.Terminal) — off limits"),
            "{listed}"
        );
    }

    #[test]
    fn password_fields_are_never_set() {
        let (apps, cu) = rig();
        cu.app_state("chat", "Notes").unwrap();
        let set = act(serde_json::json!({"action": "set_value", "element_index": 2, "value": "x"}));
        assert_eq!(
            cu.app_act("chat", "Notes", set).unwrap_err(),
            ComputerUseError::SecureInput
        );
        assert!(apps.steps.lock().unwrap().is_empty());
        // The state survives a refused action.
        let set = act(serde_json::json!({"action": "set_value", "element_index": 3, "value": "x"}));
        cu.app_act("chat", "Notes", set).unwrap();
    }

    #[test]
    fn steps_that_need_the_front_point_to_the_whole_screen_tools() {
        let (apps, cu) = rig();
        cu.app_state("chat", "Notes").unwrap();
        apps.foreground.store(true, Ordering::SeqCst);
        let error = cu
            .app_act(
                "chat",
                "Notes",
                act(serde_json::json!({"action": "click", "element_index": 1})),
            )
            .unwrap_err();
        assert!(matches!(error, ComputerUseError::NeedsForeground(_)));
        assert!(error.to_string().contains("computer_action"), "{error}");
    }

    #[test]
    fn what_accessibility_cannot_do_goes_to_the_window_as_pointer_input() {
        let (apps, cu) = rig();
        cu.app_state("chat", "Notes").unwrap();
        apps.takes_pointer.store(true, Ordering::SeqCst);
        let run = |value| {
            cu.app_act("chat", "Notes", act(value)).unwrap();
            apps.steps.lock().unwrap().pop().unwrap()
        };
        // An element with an action keeps using it.
        let plain = run(serde_json::json!({"action": "click", "element_index": 1}));
        assert_eq!(plain, "click 1");
        // Unless the agent says the action did nothing, or holds keys.
        let sent = run(serde_json::json!({"action": "click", "element_index": 1, "pointer": true}));
        assert!(sent.starts_with("pointer Click { at: Element(1)"), "{sent}");
        let held =
            run(serde_json::json!({"action": "click", "element_index": 1, "modifiers": ["ctrl"]}));
        assert!(held.contains("modifiers: [Ctrl]"), "{held}");
        let dragged = run(serde_json::json!({
            "action": "drag", "element_index": 1, "to_x": 10, "to_y": 10,
        }));
        assert!(
            dragged.starts_with("pointer Drag { from: Element(1), to: Point"),
            "{dragged}"
        );
        // And what has no action at all.
        apps.foreground.store(true, Ordering::SeqCst);
        let canvas = run(serde_json::json!({"action": "click", "x": 30, "y": 5}));
        assert!(canvas.starts_with("pointer Click { at: Point"), "{canvas}");
        let wheel = run(serde_json::json!({
            "action": "scroll", "element_index": 0, "direction": "down",
        }));
        assert!(wheel.starts_with("pointer Scroll"), "{wheel}");
    }

    #[test]
    fn the_hidden_desktop_is_there_while_both_switches_are_on() {
        let (apps, cu) = rig();
        let there = || *apps.hidden.lock().unwrap();
        assert_eq!(cu.view().hidden_desktop, Some(false), "off until asked for");
        assert!(!there());
        cu.set_hidden_desktop(true).unwrap();
        assert!(there());
        // Computer Use off takes it away, and on brings it back.
        cu.set_enabled(false).unwrap();
        assert!(!there());
        assert_eq!(cu.view().hidden_desktop, Some(true), "the choice stays");
        cu.set_enabled(true).unwrap();
        assert!(there());
        cu.set_hidden_desktop(false).unwrap();
        assert!(!there());
        // Chosen while Computer Use is off, it waits for it.
        cu.set_enabled(false).unwrap();
        cu.set_hidden_desktop(true).unwrap();
        assert!(!there());
        cu.set_enabled(true).unwrap();
        assert!(there());
    }

    #[test]
    fn a_hidden_desktop_windows_refuses_is_shown_as_off() {
        let (apps, cu) = rig();
        apps.no_desktop.store(true, Ordering::SeqCst);
        assert!(cu.set_hidden_desktop(true).is_err());
        assert_eq!(cu.view().hidden_desktop, Some(false));
        cu.set_enabled(false).unwrap();
        cu.set_hidden_desktop(true).unwrap();
        cu.set_enabled(true).unwrap();
        assert!(cu.enabled(), "the rest works on");
        assert_eq!(cu.view().hidden_desktop, Some(false));
    }

    #[test]
    fn agents_read_where_an_app_is_and_are_not_sent_to_the_users_pointer() {
        let (apps, cu) = rig();
        let click = || act(serde_json::json!({"action": "click", "element_index": 1}));
        let note = cu.app_state("chat", "Notes").unwrap().note;
        assert!(note.starts_with("Notes in the background."), "{note}");
        cu.set_hidden_desktop(true).unwrap();
        let note = cu.app_state("chat", "Notes").unwrap().note;
        assert!(note.starts_with("Notes on your hidden desktop"), "{note}");
        assert!(cu.list_apps("chat").unwrap().contains("hidden desktop"));
        let quiet = cu.app_act("chat", "Notes", click()).unwrap().note;
        assert!(!quiet.contains("computer_action"), "{quiet}");
        apps.foreground.store(true, Ordering::SeqCst);
        let error = cu.app_act("chat", "Notes", click()).unwrap_err();
        assert!(matches!(error, ComputerUseError::NotWhileHidden(_)));
        assert!(!error.to_string().contains("computer_action"), "{error}");
    }

    #[test]
    fn a_drag_with_no_background_route_says_so() {
        let (apps, cu) = rig();
        cu.app_state("chat", "Notes").unwrap();
        let drag = serde_json::json!({
            "action": "drag", "element_index": 1, "to_element_index": 3,
        });
        let error = cu.app_act("chat", "Notes", act(drag)).unwrap_err();
        assert!(matches!(error, ComputerUseError::NeedsForeground(_)));
        assert!(apps.steps.lock().unwrap().is_empty());
        for bad in [
            serde_json::json!({"action": "drag", "element_index": 1}),
            serde_json::json!({"action": "drag", "element_index": 1, "to_x": 4}),
            serde_json::json!({"action": "click", "element_index": 1, "modifiers": ["win"]}),
        ] {
            assert!(act(bad.clone()).parse().is_err(), "{bad}");
        }
    }

    #[test]
    fn app_mode_follows_the_switch_and_the_holder() {
        let (_, cu) = rig();
        cu.app_state("chat-a", "Notes").unwrap();
        assert_eq!(
            cu.app_state("chat-b", "Notes").unwrap_err(),
            ComputerUseError::InUse("chat-a".into())
        );
        cu.set_enabled(false).unwrap();
        assert_eq!(
            cu.app_state("chat-a", "Notes").unwrap_err(),
            ComputerUseError::Disabled
        );
        assert!(cu.view().app.is_none());
        // Off and on again: the old state is gone.
        cu.set_enabled(true).unwrap();
        let click = act(serde_json::json!({"action": "click", "element_index": 1}));
        assert!(cu.app_act("chat-a", "Notes", click).is_err());
    }
}
