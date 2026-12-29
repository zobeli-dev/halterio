//! The agent's own desktop (experimental, off until the user turns it on).
//!
//! Windows can hold more than one desktop in a session, and shows one. Apps
//! an agent opens start on a second one: they have real windows there, take
//! posted input and accessibility actions, and draw, but nothing they do can
//! cover the user's windows or take their keyboard. It needs no rights and no
//! second sign-in.
//!
//! A thread sees the windows of the desktop it is attached to, so everything
//! that concerns an app over there runs on a short-lived thread attached to it
//! ([`Desktops::there`]); the code itself is the same as on the user's desktop.
//!
//! What it does not do:
//! - An app the user already has open is used where it is. Most apps run once,
//!   and starting them again would open a window in front of the user.
//! - The real pointer and keyboard belong to the user's desktop, so a step
//!   that needs them has no way out over there.
//! - Store apps are started by Windows itself, on the user's desktop.
//!
//! Nobody can see or close what is left over there, so it is closed when the
//! user turns the feature or Computer Use off, and by the next engine if this
//! one had no chance to.

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::ptr::null;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ELEVATION_REQUIRED, GetLastError};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, CreateDesktopW, HDESK, OpenDesktopW, SetThreadDesktop,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, OpenProcess, PROCESS_INFORMATION, PROCESS_TERMINATE, STARTUPINFOW,
    TerminateProcess,
};
use windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE;

use super::Rgba;
use super::apps::{AppDesktop, AppRef, AppSummary, Handle, Performed, Pointer, Snapshot, Step};
use super::protected::TargetApp;
use super::windows::wide;
use super::windows_apps::{self, Launch, WinApps};

const GENERIC_ALL: u32 = 0x1000_0000;
/// How long apps get to close by themselves.
const CLOSES: Duration = Duration::from_secs(3);

/// A desktop of this name, kept for as long as the value or a program on it
/// lives.
struct Hidden {
    desktop: HDESK,
    name: String,
}

// SAFETY: a kernel handle, usable from any thread.
unsafe impl Send for Hidden {}
// SAFETY: as above.
unsafe impl Sync for Hidden {}

impl Drop for Hidden {
    fn drop(&mut self) {
        // SAFETY: a handle this value owns; no thread is attached any more.
        unsafe { CloseDesktop(self.desktop) };
    }
}

impl Hidden {
    /// The desktop, new or left from an engine before this one.
    fn create(name: String) -> anyhow::Result<Self> {
        let wide_name = wide(&name);
        // SAFETY: a null-terminated name; the rest is reserved or default.
        let desktop =
            unsafe { CreateDesktopW(wide_name.as_ptr(), null(), null(), 0, GENERIC_ALL, null()) };
        if desktop.is_null() {
            // SAFETY: reads this thread's last error.
            bail!(
                "Windows could not make the hidden desktop (error {})",
                unsafe { GetLastError() }
            );
        }
        Ok(Hidden { desktop, name })
    }

    fn existing(name: String) -> Option<Self> {
        let wide_name = wide(&name);
        // SAFETY: a null-terminated name.
        let desktop = unsafe { OpenDesktopW(wide_name.as_ptr(), 0, 0, GENERIC_ALL) };
        (!desktop.is_null()).then_some(Hidden { desktop, name })
    }

    /// Run `work` on a thread that sees this desktop's windows.
    fn run<T: Send>(&self, work: impl FnOnce() -> T + Send) -> anyhow::Result<T> {
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    // SAFETY: a fresh thread, without windows or hooks.
                    if unsafe { SetThreadDesktop(self.desktop) } == 0 {
                        // SAFETY: reads this thread's last error.
                        bail!(
                            "the hidden desktop is out of reach (Windows error {})",
                            unsafe { GetLastError() }
                        );
                    }
                    Ok(work())
                })
                .join()
                .map_err(|_| anyhow!("the step on the hidden desktop panicked"))?
        })
    }

    /// Start `executable` here. Agents have no say in `arguments`.
    fn start(&self, executable: &Path, arguments: &str) -> anyhow::Result<u32> {
        let file = wide(executable);
        let mut command = wide(format!("\"{}\" {arguments}", executable.display()));
        let mut desktop = wide(format!("WinSta0\\{}", self.name));
        let home = std::env::var_os("USERPROFILE").map(wide);
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: desktop.as_mut_ptr(),
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: null-terminated strings that outlive the call; both handles
        // are closed.
        unsafe {
            if CreateProcessW(
                file.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                0,
                null(),
                home.as_ref().map_or(null(), |dir| dir.as_ptr()),
                &startup,
                &mut process,
            ) == 0
            {
                match GetLastError() {
                    ERROR_ELEVATION_REQUIRED => {
                        bail!("it runs as administrator, which the hidden desktop cannot offer")
                    }
                    error => bail!("Windows could not start it (error {error})"),
                }
            }
            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);
        }
        Ok(process.dwProcessId)
    }

    /// Close every app here: politely, then for good.
    fn clear(&self) {
        // This process is here too, through UI Automation. And a program that
        // also has windows in front of the user is theirs.
        let mut spared: BTreeSet<u32> = windows_apps::window_owners().into_iter().collect();
        spared.insert(std::process::id());
        let left = || -> BTreeSet<u32> {
            self.run(windows_apps::window_owners)
                .unwrap_or_default()
                .into_iter()
                .filter(|pid| !spared.contains(pid))
                .collect()
        };
        if left().is_empty() {
            return;
        }
        let _ = self.run(|| {
            for (window, pid) in windows_apps::open_windows() {
                if !spared.contains(&pid) {
                    let _ = windows_apps::post(window, WM_CLOSE, 0, 0);
                }
            }
        });
        let started = Instant::now();
        while started.elapsed() < CLOSES {
            if left().is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        for pid in left() {
            // SAFETY: a handle opened and closed here.
            unsafe {
                let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
                if !process.is_null() {
                    TerminateProcess(process, 1);
                    CloseHandle(process);
                }
            }
        }
    }
}

/// Another Halterio, with other data, has a desktop of its own.
fn desktop_name() -> String {
    let mut hasher = std::hash::DefaultHasher::new();
    super::saved::path().hash(&mut hasher);
    if cfg!(test) {
        // Tests run side by side.
        std::process::id().hash(&mut hasher);
    }
    format!("HalterioAgent-{:016x}", hasher.finish())
}

/// Close what an engine that ended abruptly left on its hidden desktop.
pub(super) fn sweep() {
    std::thread::spawn(|| {
        if let Some(hidden) = Hidden::existing(desktop_name()) {
            tracing::info!("computer use: closing what was left on the hidden desktop");
            hidden.clear();
        }
    });
}

/// App mode over both desktops.
pub(super) struct Desktops {
    /// On the user's desktop.
    here: WinApps,
    /// On the agent's.
    own: WinApps,
    hidden: Mutex<Option<Arc<Hidden>>>,
}

impl Desktops {
    pub(super) fn new() -> Self {
        Desktops {
            here: WinApps::new(),
            own: WinApps::new(),
            hidden: Mutex::new(None),
        }
    }

    fn hidden(&self) -> Option<Arc<Hidden>> {
        self.hidden
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Do `work` where `app` has its window.
    fn at<T: Send>(
        &self,
        app: &AppRef,
        work: impl FnOnce(&WinApps) -> anyhow::Result<T> + Send,
    ) -> anyhow::Result<T> {
        match self.hidden() {
            Some(hidden) if has_window(&hidden, app.pid) => hidden.run(|| work(&self.own))?,
            _ => work(&self.here),
        }
    }
}

fn has_window(hidden: &Hidden, pid: i32) -> bool {
    hidden
        .run(|| windows_apps::main_window(pid as u32).is_some())
        .unwrap_or(false)
}

impl AppDesktop for Desktops {
    fn list(&self) -> anyhow::Result<Vec<AppSummary>> {
        let mut apps = self.here.list()?;
        if let Some(hidden) = self.hidden() {
            let own = hidden.run(|| self.own.list())??;
            apps.retain(|app| own.iter().all(|o| o.app.pid != app.app.pid));
            apps.extend(own.into_iter().map(|app| AppSummary {
                hidden: true,
                ..app
            }));
        }
        Ok(apps)
    }

    fn open(&self, query: &str, allow: &dyn Fn(&TargetApp) -> bool) -> anyhow::Result<AppRef> {
        let Some(hidden) = self.hidden() else {
            return self.here.open(query, allow);
        };
        if let Some(app) = hidden.run(|| windows_apps::running(query))? {
            return Ok(app);
        }
        if let Some(app) = windows_apps::running(query) {
            return Ok(app);
        }
        let install = windows_apps::find_installed(query)?;
        if !allow(&install.target) {
            return Ok(AppRef {
                target: install.target,
                pid: 0,
            });
        }
        let over_there = hidden.run(windows_apps::app_pids)?;
        // One that is already running without a window, or a Store app, opens
        // on the user's desktop after all; there it is kept from the front.
        let mut launch = Launch::prepare(query, &install);
        launch.child = Some(hidden.start(&install.executable, "")?);
        launch.wait(|launch| {
            hidden
                .run(|| launch.found(&over_there))
                .ok()
                .flatten()
                .inspect(|_| std::thread::sleep(windows_apps::FILLS_IN))
        })
    }

    fn snapshot(&self, app: &AppRef, expanded: Option<&str>) -> anyhow::Result<Snapshot> {
        self.at(app, |apps| apps.snapshot(app, expanded))
    }

    fn capture(&self, app: &AppRef, snapshot: &Snapshot) -> Option<Rgba> {
        self.at(app, |apps| Ok(apps.capture(app, snapshot)))
            .ok()
            .flatten()
    }

    fn hit(&self, app: &AppRef, snapshot: &Snapshot, fx: f64, fy: f64) -> anyhow::Result<Handle> {
        self.at(app, |apps| apps.hit(app, snapshot, fx, fy))
    }

    fn perform(&self, app: &AppRef, step: Step<'_>) -> anyhow::Result<Performed> {
        self.at(app, |apps| apps.perform(app, step))
    }

    fn pointer(
        &self,
        app: &AppRef,
        snapshot: &Snapshot,
        input: &Pointer<'_>,
    ) -> Option<anyhow::Result<Performed>> {
        self.at(app, |apps| Ok(apps.pointer(app, snapshot, input)))
            .unwrap_or_else(|error| Some(Err(error)))
    }

    fn has_hidden_desktop(&self) -> bool {
        true
    }

    fn set_hidden_desktop(&self, on: bool) -> anyhow::Result<()> {
        let mut hidden = self.hidden.lock().unwrap_or_else(|e| e.into_inner());
        if on {
            if hidden.is_none() {
                *hidden = Some(Arc::new(Hidden::create(desktop_name())?));
            }
        } else if let Some(gone) = hidden.take() {
            // Under the lock, so that nothing new opens there meanwhile.
            gone.clear();
        }
        Ok(())
    }

    fn on_hidden_desktop(&self, app: &AppRef) -> Option<bool> {
        Some(has_window(&*self.hidden()?, app.pid))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::action::{Chord, MouseButton};
    use super::*;

    fn index(seen: &Snapshot, role: &str, label: &str) -> usize {
        seen.nodes
            .iter()
            .position(|n| n.role == role && n.label.contains(label))
            .unwrap_or_else(|| panic!("no {role} {label}: {:#?}", seen.nodes))
    }

    #[test]
    #[ignore = "starts Chrome on a hidden desktop"]
    fn live_hidden_chrome() {
        live("chrome");
    }

    #[test]
    #[ignore = "starts Edge on a hidden desktop"]
    fn live_hidden_edge() {
        live("msedge");
    }

    #[test]
    #[ignore = "starts VS Code on a hidden desktop"]
    fn live_hidden_code() {
        live("Code");
    }

    /// An app with settings of its own, found and used on the hidden desktop.
    /// Prints what it sees and saves the pictures.
    fn live(wanted: &str) {
        let programs =
            |var: &str, rest: &str| PathBuf::from(std::env::var_os(var).unwrap()).join(rest);
        let temp = tempfile::tempdir().unwrap();
        let page = temp.path().join("page.html");
        std::fs::write(
            &page,
            "<title>Form</title><label>Name <input id=n></label><select id=s aria-label=Size>\
             <option>Small<option>Large</select><button onclick=\"document.title='Hi '+n.value+' '+s.value\">\
             Greet</button><canvas id=c width=300 height=200 style='background:#28f'></canvas>\
             <script>c.onclick=e=>document.title='Canvas '+e.offsetX+','+e.offsetY</script>",
        )
        .unwrap();
        let desktops = Desktops::new();
        desktops.set_hidden_desktop(true).unwrap();
        let hidden = desktops.hidden().unwrap();
        let profile = |name: &str| temp.path().join(name).display().to_string();
        let browser = |name: &str| {
            format!(
                "--user-data-dir=\"{}\" --no-first-run --no-default-browser-check \"{}\"",
                profile(name),
                page.display()
            )
        };
        let apps = [
            (
                "chrome",
                programs("ProgramFiles", r"Google\Chrome\Application\chrome.exe"),
                browser("chrome"),
            ),
            (
                "msedge",
                programs(
                    "ProgramFiles(x86)",
                    r"Microsoft\Edge\Application\msedge.exe",
                ),
                browser("edge"),
            ),
            (
                "Code",
                programs("LOCALAPPDATA", r"Programs\Microsoft VS Code\Code.exe"),
                format!(
                    "--user-data-dir=\"{}\" --extensions-dir=\"{}\" --skip-welcome --disable-workspace-trust \"{}\"",
                    profile("code"),
                    profile("ext"),
                    page.display()
                ),
            ),
        ];
        let allow = |_: &TargetApp| true;
        for (name, executable, arguments) in apps.iter().filter(|app| app.0 == wanted) {
            if !executable.exists() {
                println!("{name}: not installed at {}", executable.display());
                continue;
            }
            let started = Instant::now();
            let pid = hidden.start(executable, arguments).unwrap();
            while !has_window(&hidden, pid as i32) && started.elapsed() < Duration::from_secs(15) {
                std::thread::sleep(Duration::from_millis(100));
            }
            println!(
                "\n{name}: window after {:?}: {}",
                started.elapsed(),
                has_window(&hidden, pid as i32)
            );
            std::thread::sleep(Duration::from_secs(2));
            let app = desktops.open(name, &allow).unwrap();
            assert_eq!(app.pid, pid as i32);
            assert_eq!(desktops.on_hidden_desktop(&app), Some(true));
            let look = |what: &str| {
                let started = Instant::now();
                let seen = desktops.snapshot(&app, None).unwrap();
                match &seen.pixels {
                    Ok(p) => {
                        let file =
                            std::env::temp_dir().join(format!("halterio-hidden-{name}-{what}.png"));
                        std::fs::write(file, super::super::pixels::encode_png(p).unwrap()).unwrap();
                        println!(
                            "  {what}: {} elements, {}x{}, blank {}, title {:?}, {:?}",
                            seen.nodes.len(),
                            p.width,
                            p.height,
                            super::super::windows_capture::blank(p),
                            seen.window_title,
                            started.elapsed()
                        );
                    }
                    Err(why) => {
                        println!("  {what}: {} elements, no picture: {why}", seen.nodes.len())
                    }
                }
                seen
            };
            let click = |seen: &Snapshot, at: usize| {
                let step = Step::Click {
                    element: &seen.elements[at],
                    button: MouseButton::Left,
                    clicks: 1,
                };
                let done = desktops.perform(&app, step).or_else(|_| {
                    desktops
                        .pointer(
                            &app,
                            seen,
                            &Pointer::Click {
                                at: super::super::apps::Place::Element(at),
                                button: MouseButton::Left,
                                clicks: 1,
                                modifiers: &[],
                            },
                        )
                        .unwrap()
                });
                println!(
                    "  click {}: {:?}",
                    seen.nodes[at].label,
                    done.map(|d| d.how)
                );
                std::thread::sleep(Duration::from_millis(400));
            };
            let key = |chord: &str| {
                let done = desktops.perform(
                    &app,
                    Step::Key {
                        chord: &Chord::parse(chord).unwrap(),
                    },
                );
                println!("  {chord}: {:?}", done.map(|d| d.how));
                std::thread::sleep(Duration::from_millis(500));
            };
            let write = |text: &str| {
                println!(
                    "  type: {:?}",
                    desktops.perform(&app, Step::Type { text }).map(|d| d.how)
                );
                std::thread::sleep(Duration::from_millis(400));
            };
            let seen = look("start");
            if *name == "Code" {
                key("ctrl+n");
                write("hello from the hidden desktop");
                look("typed");
                key("ctrl+shift+p");
                write("about");
                let seen = look("palette");
                println!(
                    "  palette lists: {:?}",
                    seen.nodes
                        .iter()
                        .filter(|n| n.role == "listItem")
                        .take(4)
                        .map(|n| &n.label)
                        .collect::<Vec<_>>()
                );
                key("escape");
            } else {
                click(&seen, index(&seen, "edit", "Name"));
                write("Ada");
                let seen = look("typed");
                click(&seen, index(&seen, "comboBox", "Size"));
                let seen = look("list");
                click(&seen, index(&seen, "listItem", "Large"));
                let seen = look("chosen");
                click(&seen, index(&seen, "button", "Greet"));
                let seen = look("greeted");
                assert!(
                    seen.window_title
                        .as_deref()
                        .unwrap_or("")
                        .contains("Hi Ada Large"),
                    "{:?}",
                    seen.window_title
                );
                key("ctrl+t");
                look("tab");
            }
        }
        println!(
            "\nlist: {:?}",
            desktops
                .list()
                .unwrap()
                .iter()
                .map(|a| (&a.app.target.name, a.hidden))
                .collect::<Vec<_>>()
        );
        let started = Instant::now();
        desktops.set_hidden_desktop(false).unwrap();
        println!(
            "closed in {:?}, left {:?}",
            started.elapsed(),
            hidden.run(|| windows_apps::open_windows().len()).unwrap()
        );
        assert_eq!(
            hidden.run(|| windows_apps::open_windows().len()).unwrap(),
            0
        );
        std::thread::sleep(Duration::from_millis(500));
    }

    /// The whole way: a program by name, started, used, closed with the switch.
    #[test]
    #[ignore = "starts the character map on a hidden desktop"]
    fn live_hidden_launch() {
        let desktops = Desktops::new();
        desktops.set_hidden_desktop(true).unwrap();
        let started = Instant::now();
        let app = desktops.open("charmap", &|_| true).unwrap();
        println!("\nopened {:?} in {:?}", app, started.elapsed());
        assert_eq!(desktops.on_hidden_desktop(&app), Some(true));
        assert!(
            windows_apps::running("charmap").is_none(),
            "it shows on the user's desktop"
        );
        let seen = desktops.snapshot(&app, None).unwrap();
        println!(
            "{} elements, picture {:?}",
            seen.nodes.len(),
            seen.pixels
                .as_ref()
                .map(super::super::windows_capture::blank)
        );
        assert_eq!(
            desktops.open("charmap", &|_| true).unwrap(),
            app,
            "it is started once"
        );
        desktops.set_hidden_desktop(false).unwrap();
        assert_eq!(desktops.on_hidden_desktop(&app), None);
        assert!(desktops.hidden().is_none());
    }
}
