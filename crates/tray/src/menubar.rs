//! `halterio-menubar`: the macOS menu bar icon's process, started by the
//! background engine ([`crate::macos`]). It reads the menu as JSON lines on
//! stdin, writes each choice as a JSON line on stdout, and quits when stdin
//! closes (the engine stopped). It also draws the pill at the notch while
//! agents work ([`crate::notch`]). It does nothing else — no permissions, no
//! network — so its separate identity costs the app nothing.

use std::cell::RefCell;
use std::ffi::c_void;
use std::io::{BufRead as _, Write as _};

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSImage, NSMenu, NSMenuItem, NSStatusBar,
    NSStatusItem,
};
use objc2_foundation::{NSData, NSSize, NSString};

use crate::{MenuItem, TrayAction, TrayMenu, menu_items};

/// The Halterio mark as a template image (black on clear; macOS tints it for
/// the menu bar), 2x pixels.
const ICON: &[u8] = include_bytes!("../assets/menubar-template@2x.png");
/// The icon's size in points: 37×32 pixels at 2x.
const ICON_SIZE: NSSize = NSSize::new(18.5, 16.0);
/// `NSVariableStatusItemLength`.
const VARIABLE_LENGTH: f64 = -1.0;

struct State {
    item: Retained<NSStatusItem>,
    target: Retained<Target>,
    /// The action behind each menu item's tag.
    actions: Vec<TrayAction>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HalterioMenubarTarget"]
    struct Target;
    unsafe impl NSObjectProtocol for Target {}
    impl Target {
        #[unsafe(method(choose:))]
        fn choose(&self, sender: &NSMenuItem) {
            let action = STATE.with_borrow(|state| {
                let index = usize::try_from(sender.tag()).ok()?;
                state.as_ref()?.actions.get(index).cloned()
            });
            if let Some(action) = action {
                report(&action);
            }
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let object = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(object), init] }
    }
}

/// Run the helper until stdin closes.
pub fn run() -> ! {
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("halterio-menubar must run on the main thread");
        std::process::exit(2);
    };
    let app = NSApplication::sharedApplication(mtm);
    // No Dock icon, no app menu: only the status item.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let item = NSStatusBar::systemStatusBar().statusItemWithLength(VARIABLE_LENGTH);
    if let Some(button) = item.button(mtm) {
        let data = NSData::with_bytes(ICON);
        if let Some(image) = NSImage::initWithData(mtm.alloc(), &data) {
            image.setSize(ICON_SIZE);
            image.setTemplate(true);
            button.setImage(Some(&image));
        } else {
            button.setTitle(&NSString::from_str("H"));
        }
        button.setToolTip(Some(&NSString::from_str("Halterio")));
    }
    STATE.set(Some(State {
        item,
        target: Target::new(mtm),
        actions: Vec::new(),
    }));
    show(&TrayMenu::default(), mtm);

    let _ = std::thread::Builder::new()
        .name("menubar-input".into())
        .spawn(|| {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if let Ok(menu) = serde_json::from_str::<TrayMenu>(&line) {
                    on_main(move || {
                        if let Some(mtm) = MainThreadMarker::new() {
                            show(&menu, mtm);
                        }
                    });
                }
            }
            // The engine is gone (or stopping): so is its icon.
            std::process::exit(0);
        });
    app.run();
    std::process::exit(0);
}

/// Rebuild the status item's menu from `menu`.
fn show(menu: &TrayMenu, mtm: MainThreadMarker) {
    STATE.with_borrow_mut(|state| {
        let Some(state) = state.as_mut() else {
            return;
        };
        let native = NSMenu::new(mtm);
        native.setAutoenablesItems(false);
        let mut actions = Vec::new();
        for item in menu_items(menu, true) {
            let native_item = match item {
                MenuItem::Separator => NSMenuItem::separatorItem(mtm),
                MenuItem::Disabled(label) => {
                    let entry = new_item(&label, mtm);
                    entry.setEnabled(false);
                    entry
                }
                MenuItem::Action { label, action } => {
                    let entry = new_item(&label, mtm);
                    unsafe {
                        entry.setAction(Some(sel!(choose:)));
                        entry.setTarget(Some(&state.target));
                    }
                    entry.setTag(actions.len() as isize);
                    actions.push(action);
                    entry
                }
            };
            native.addItem(&native_item);
        }
        state.actions = actions;
        state.item.setMenu(Some(&native));
    });
    crate::notch::update(&menu.activity, mtm);
}

fn new_item(label: &str, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(label),
            None,
            &NSString::from_str(""),
        )
    }
}

/// Hand a choice to the engine. Without it there's nothing to report to.
pub(crate) fn report(action: &TrayAction) {
    let Ok(line) = serde_json::to_string(action) else {
        return;
    };
    let mut stdout = std::io::stdout().lock();
    if writeln!(stdout, "{line}")
        .and_then(|()| stdout.flush())
        .is_err()
    {
        std::process::exit(0);
    }
}

/// Run `work` on the main thread, through the main dispatch queue that
/// `-[NSApplication run]` services.
fn on_main(work: impl FnOnce() + Send + 'static) {
    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(
            queue: *const c_void,
            context: *mut c_void,
            work: extern "C" fn(*mut c_void),
        );
    }
    extern "C" fn trampoline(context: *mut c_void) {
        let work = unsafe { Box::from_raw(context as *mut Box<dyn FnOnce() + Send>) };
        work();
    }
    let boxed: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(work));
    unsafe {
        dispatch_async_f(
            &raw const _dispatch_main_q,
            Box::into_raw(boxed) as *mut c_void,
            trampoline,
        );
    }
}
