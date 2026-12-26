//! Linux: the Annotate shortcut's press and release.
//!
//! - X11: a passive key grab on the root window (the key never reaches the
//!   app in front), with XKB detectable auto-repeat so a held key repeats
//!   only its press; where the server refuses that, a release counts once
//!   [`RELEASE_GRACE`] passes without a new press. After Hex's X11 grabs
//!   (`src/linux/input/x11.rs`, MIT, Anomaly).
//! - Wayland: the desktop's GlobalShortcuts portal, whose `Activated` and
//!   `Deactivated` are the press and release. Some desktops never send the
//!   release (Hyprland 0.56 when the modifier comes up first): a second
//!   press with no release between marks it ([`release_missing`]), and as in
//!   Hex, drawing then goes through the capsule's Draw button.
//! - Anywhere: `halterio annotate down|up|toggle` (see `super::linux`), for
//!   desktops without the portal (Sway): bind `down` to a key's press and
//!   `up` to its release.
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

use futures::channel::mpsc;
use halterio_annotate::platform::{Session, session};

use super::{Combo, Key};

/// Without detectable auto-repeat, a release this long without a new press
/// is the real one.
const RELEASE_GRACE: Duration = Duration::from_millis(50);

static SENDER: Mutex<Option<mpsc::UnboundedSender<Key>>> = Mutex::new(None);

/// A press or release from somewhere other than the shortcut (a command).
pub(crate) fn inject(key: Key) {
    if let Some(tx) = SENDER.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.unbounded_send(key);
    }
}

/// How the shortcut stands, for Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Checking,
    Ready,
    /// Wayland without a GlobalShortcuts portal.
    NoPortal,
    /// The portal (or the person) didn't bind it.
    Refused,
}

static STATUS: AtomicU8 = AtomicU8::new(0);
static RELEASE_MISSING: AtomicBool = AtomicBool::new(false);

fn set_status(status: Status) {
    STATUS.store(status as u8, Ordering::Release);
}

pub(crate) fn status() -> Status {
    match STATUS.load(Ordering::Acquire) {
        1 => Status::Ready,
        2 => Status::NoPortal,
        3 => Status::Refused,
        _ => Status::Checking,
    }
}

/// The desktop didn't report a release: holding the shortcut can't draw.
pub(crate) fn release_missing() -> bool {
    RELEASE_MISSING.load(Ordering::Acquire)
}

/// The fixture: no portal, and releases missing.
#[cfg(feature = "annotate-fixture")]
pub(crate) fn fixture_missing() {
    set_status(Status::NoPortal);
    RELEASE_MISSING.store(true, Ordering::Release);
}

pub(super) fn start() -> Option<mpsc::UnboundedReceiver<Key>> {
    let (tx, rx) = mpsc::unbounded();
    *SENDER.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx.clone());
    match session() {
        Session::X11 => x11::start(tx),
        Session::Wayland => portal::start(tx),
        Session::None => {}
    }
    Some(rx)
}

/// Registers `combo` in place of the current one; `None` releases it. On
/// Wayland the portal answers later, so this says yes and [`status`] tells.
pub(super) fn register(combo: Option<&Combo>) -> bool {
    match session() {
        Session::X11 => x11::register(combo),
        Session::Wayland => {
            portal::register(combo);
            true
        }
        Session::None => false,
    }
}

/// Presses and releases from X11 key events (see the module's docs).
#[derive(Debug, Default)]
struct Keys {
    held: bool,
    releasing: Option<std::time::Instant>,
    detectable_repeat: bool,
}

impl Keys {
    fn press(&mut self) -> Option<Key> {
        if self.releasing.take().is_some() || self.held {
            return None;
        }
        self.held = true;
        Some(Key::Down)
    }

    fn release(&mut self, now: std::time::Instant) -> Option<Key> {
        if !self.held {
            return None;
        }
        if self.detectable_repeat {
            self.held = false;
            return Some(Key::Up);
        }
        self.releasing = Some(now);
        None
    }

    fn expire(&mut self, now: std::time::Instant) -> Option<Key> {
        let at = self.releasing?;
        if now.saturating_duration_since(at) < RELEASE_GRACE {
            return None;
        }
        self.releasing = None;
        self.held = false;
        Some(Key::Up)
    }
}

mod x11 {
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use futures::channel::mpsc;
    use x11rb::connection::Connection as _;
    use x11rb::protocol::Event;
    use x11rb::protocol::xkb::{self, ConnectionExt as _};
    use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, ModMask, Window};
    use x11rb::rust_connection::RustConnection;

    use super::{Combo, Key, Keys, Status, set_status};

    struct Grab {
        conn: Arc<RustConnection>,
        root: Window,
    }

    static GRAB: Mutex<Option<Grab>> = Mutex::new(None);
    /// The grabbed key's code; 0 for none.
    static CODE: AtomicU16 = AtomicU16::new(0);

    pub(super) fn start(tx: mpsc::UnboundedSender<Key>) {
        let Ok((conn, screen)) = x11rb::connect(None) else {
            tracing::warn!("Annotate couldn't open the X11 display for its shortcut");
            return;
        };
        let conn = Arc::new(conn);
        let root = conn.setup().roots[screen].root;
        let mut keys = Keys {
            detectable_repeat: detectable_auto_repeat(&conn),
            ..Keys::default()
        };
        *GRAB.lock().unwrap_or_else(|e| e.into_inner()) = Some(Grab {
            conn: conn.clone(),
            root,
        });
        set_status(Status::Ready);
        let _ = std::thread::Builder::new()
            .name("annotate-x11-shortcut".into())
            .spawn(move || {
                while !tx.is_closed() {
                    let now = Instant::now();
                    loop {
                        let event = match conn.poll_for_event() {
                            Ok(Some(event)) => event,
                            Ok(None) => break,
                            Err(e) => {
                                tracing::warn!(error = %e, "Annotate's X11 shortcut stopped");
                                return;
                            }
                        };
                        let code = CODE.load(Ordering::Acquire);
                        let key = match event {
                            Event::KeyPress(e) if u16::from(e.detail) == code => keys.press(),
                            Event::KeyRelease(e) if u16::from(e.detail) == code => {
                                keys.release(now)
                            }
                            _ => None,
                        };
                        if let Some(key) = key {
                            let _ = tx.unbounded_send(key);
                        }
                    }
                    if let Some(key) = keys.expire(Instant::now()) {
                        let _ = tx.unbounded_send(key);
                    }
                    std::thread::sleep(Duration::from_millis(8));
                }
            });
    }

    /// XKB detectable auto-repeat: a held key repeats only its press, so a
    /// release is always physical. Whether the server granted it.
    fn detectable_auto_repeat(conn: &RustConnection) -> bool {
        const CORE_KEYBOARD: xkb::DeviceSpec = 0x0100;
        (|| -> anyhow::Result<bool> {
            if !conn.xkb_use_extension(1, 0)?.reply()?.supported {
                return Ok(false);
            }
            let flag = xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT;
            let reply = conn
                .xkb_per_client_flags(
                    CORE_KEYBOARD,
                    flag,
                    flag,
                    xkb::BoolCtrl::from(0u32),
                    xkb::BoolCtrl::from(0u32),
                    xkb::BoolCtrl::from(0u32),
                )?
                .reply()?;
            Ok(u32::from(reply.value) & u32::from(flag) != 0)
        })()
        .unwrap_or(false)
    }

    pub(super) fn register(combo: Option<&Combo>) -> bool {
        let grab = GRAB.lock().unwrap_or_else(|e| e.into_inner());
        let Some(grab) = grab.as_ref() else {
            return false;
        };
        let old = CODE.swap(0, Ordering::AcqRel);
        if old != 0 {
            let _ = grab
                .conn
                .ungrab_key(old as u8, grab.root, ModMask::ANY)
                .map(|c| c.check());
        }
        let Some(combo) = combo else {
            let _ = grab.conn.flush();
            return true;
        };
        match grab_key(&grab.conn, grab.root, combo) {
            Ok(code) => {
                CODE.store(u16::from(code), Ordering::Release);
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "Annotate's X11 shortcut couldn't be grabbed");
                false
            }
        }
    }

    fn grab_key(conn: &RustConnection, root: Window, combo: &Combo) -> anyhow::Result<u8> {
        let setup = conn.setup();
        let minimum = setup.min_keycode;
        let count = setup.max_keycode.saturating_sub(minimum).saturating_add(1);
        let mapping = conn.get_keyboard_mapping(minimum, count)?.reply()?;
        let per_keycode = usize::from(mapping.keysyms_per_keycode);
        anyhow::ensure!(per_keycode > 0, "X11 returned an empty keyboard map");
        let keysym = super::keysym(&combo.key)
            .ok_or_else(|| anyhow::anyhow!("no X11 key for {}", combo.key))?;
        let code = mapping
            .keysyms
            .chunks(per_keycode)
            .position(|symbols| symbols.contains(&keysym))
            .map(|index| minimum.saturating_add(index as u8))
            .ok_or_else(|| anyhow::anyhow!("{} isn’t on this keyboard", combo.key))?;
        let mut base = ModMask::from(0u16);
        for (on, bit) in [
            (combo.control, ModMask::CONTROL),
            (combo.alt, ModMask::M1),
            (combo.shift, ModMask::SHIFT),
            (combo.platform, ModMask::M4),
        ] {
            if on {
                base |= bit;
            }
        }
        // The same chord with Caps Lock and Num Lock on.
        for modifiers in [
            base,
            base | ModMask::LOCK,
            base | ModMask::M2,
            base | ModMask::LOCK | ModMask::M2,
        ] {
            if let Err(e) = conn
                .grab_key(
                    false,
                    root,
                    modifiers,
                    code,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                )?
                .check()
            {
                let _ = conn.ungrab_key(code, root, ModMask::ANY).map(|c| c.check());
                return Err(e.into());
            }
        }
        Ok(code)
    }
}

mod portal {
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;

    use ashpd::desktop::CreateSessionOptions;
    use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
    use futures::channel::mpsc;
    use futures::{FutureExt as _, StreamExt as _};

    use super::{Combo, Key, RELEASE_MISSING, Status, set_status};

    const SHORTCUT_ID: &str = "annotate";

    static DESIRED: Mutex<Option<mpsc::UnboundedSender<Option<Combo>>>> = Mutex::new(None);

    pub(super) fn register(combo: Option<&Combo>) {
        if let Some(tx) = DESIRED.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.unbounded_send(combo.cloned());
        }
    }

    pub(super) fn start(tx: mpsc::UnboundedSender<Key>) {
        let (desired_tx, mut desired_rx) = mpsc::unbounded::<Option<Combo>>();
        *DESIRED.lock().unwrap_or_else(|e| e.into_inner()) = Some(desired_tx);
        let _ = std::thread::Builder::new()
            .name("annotate-shortcut-portal".into())
            .spawn(move || {
                futures::executor::block_on(async move {
                    let mut desired = desired_rx.next().await.flatten();
                    loop {
                        let Some(combo) = desired.take() else {
                            match desired_rx.next().await {
                                Some(next) => desired = next,
                                None => return,
                            }
                            continue;
                        };
                        match listen(&tx, &combo, &mut desired_rx).await {
                            Ok(next) => desired = next,
                            Err(e) => {
                                tracing::warn!(error = %e, "Annotate's shortcut portal is unavailable");
                                set_status(if matches!(e, ashpd::Error::PortalNotFound(_)) {
                                    Status::NoPortal
                                } else {
                                    Status::Refused
                                });
                                match desired_rx.next().await {
                                    Some(next) => desired = next,
                                    None => return,
                                }
                            }
                        }
                    }
                });
            });
    }

    /// Binds `combo` and passes its presses and releases on until another
    /// combo (or none) is wanted, which it returns.
    async fn listen(
        tx: &mpsc::UnboundedSender<Key>,
        combo: &Combo,
        desired: &mut mpsc::UnboundedReceiver<Option<Combo>>,
    ) -> Result<Option<Combo>, ashpd::Error> {
        let portal = GlobalShortcuts::new().await?;
        let session = portal
            .create_session(CreateSessionOptions::default())
            .await?;
        // The session is closed however this ends: dropping it doesn't.
        let result = async {
            let trigger = super::portal_trigger(combo);
            let shortcut = NewShortcut::new(SHORTCUT_ID, "Annotate: tap to record, hold to draw")
                .preferred_trigger(Some(trigger.as_str()));
            portal
                .bind_shortcuts(&session, &[shortcut], None, BindShortcutsOptions::default())
                .await?
                .response()?;
            set_status(Status::Ready);
            let mut activated = portal.receive_activated().await?;
            let mut deactivated = portal.receive_deactivated().await?;
            let mut held = false;
            loop {
                futures::select! {
                    next = desired.next().fuse() => {
                        let next = next.flatten();
                        if next.as_ref() != Some(combo) {
                            if held {
                                let _ = tx.unbounded_send(Key::Up);
                            }
                            return Ok(next);
                        }
                    },
                    event = activated.next().fuse() => {
                        let Some(event) = event else { return Ok(None) };
                        if event.shortcut_id() != SHORTCUT_ID {
                            continue;
                        }
                        if held {
                            // The last press never came up: this desktop
                            // doesn't report releases.
                            RELEASE_MISSING.store(true, Ordering::Release);
                            let _ = tx.unbounded_send(Key::Up);
                        }
                        held = true;
                        let _ = tx.unbounded_send(Key::Down);
                    },
                    event = deactivated.next().fuse() => {
                        let Some(event) = event else { return Ok(None) };
                        if event.shortcut_id() == SHORTCUT_ID && held {
                            held = false;
                            let _ = tx.unbounded_send(Key::Up);
                        }
                    },
                }
            }
        }
        .await;
        let _ = session.close().await;
        result
    }
}

/// The xdg shortcut trigger for `combo` ("ALT+SHIFT+s", "F9").
fn portal_trigger(combo: &Combo) -> String {
    let mut parts: Vec<String> = [
        (combo.control, "CTRL"),
        (combo.alt, "ALT"),
        (combo.shift, "SHIFT"),
        (combo.platform, "LOGO"),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .map(|(_, name)| name.to_owned())
    .collect();
    let key = &combo.key;
    parts.push(if key.len() == 1 {
        key.clone()
    } else {
        key.to_uppercase()
    });
    parts.join("+")
}

/// The X keysym for a shortcut key: a letter or digit, or F1–F20.
fn keysym(key: &str) -> Option<u32> {
    if key.len() == 1 {
        let c = key.as_bytes()[0].to_ascii_lowercase();
        return c.is_ascii_alphanumeric().then_some(u32::from(c));
    }
    let n = key.strip_prefix('f')?.parse::<u32>().ok()?;
    (1..=20).contains(&n).then(|| 0xffbe + n - 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn shortcuts_map_to_x11_keysyms_and_portal_triggers() {
        assert_eq!(keysym("s"), Some(0x73));
        assert_eq!(keysym("f9"), Some(0xffc6));
        assert_eq!(keysym("f21"), None);
        let combo = Combo::parse("alt-shift-s").unwrap();
        assert_eq!(portal_trigger(&combo), "ALT+SHIFT+s");
        assert_eq!(portal_trigger(&Combo::parse("f9").unwrap()), "F9");
    }

    #[test]
    fn without_detectable_repeat_a_release_waits_out_the_grace() {
        let mut keys = Keys::default();
        let t = Instant::now();
        assert_eq!(keys.press(), Some(Key::Down));
        // Auto-repeat: a release then a press at once is still holding.
        assert_eq!(keys.release(t), None);
        assert_eq!(keys.press(), None);
        assert_eq!(keys.expire(t + RELEASE_GRACE), None);
        assert_eq!(keys.release(t), None);
        assert_eq!(keys.expire(t + RELEASE_GRACE), Some(Key::Up));
        let mut keys = Keys {
            detectable_repeat: true,
            ..Keys::default()
        };
        assert_eq!(keys.press(), Some(Key::Down));
        assert_eq!(keys.press(), None);
        assert_eq!(keys.release(t), Some(Key::Up));
    }
}
