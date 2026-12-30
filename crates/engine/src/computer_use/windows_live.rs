//! Live checks of what the agent can do to real windows while the user works
//! elsewhere: Windows Forms, WPF and Edge, each in a process of its own. They
//! open windows without activating them, so they run by hand:
//! `cargo test -p halterio-engine --lib windows_apps::live -- --ignored --nocapture --test-threads=1`

use std::os::windows::process::CommandExt;
use std::process::Command;

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, SendInput};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GW_HWNDNEXT, GW_HWNDPREV, GetCursorPos, SW_SHOWMINNOACTIVE, SetForegroundWindow, WS_EX_LAYERED,
    WS_EX_TRANSPARENT,
};

use super::super::apps::render_tree;
use super::*;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Text boxes, a canvas with a drawn-by-the-app menu, a panel with a classic
/// one, and a list. The title tells what arrived.
const FORMS: &str = r#"
Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing -TypeDefinition @'
using System.Drawing;
using System.Windows.Forms;
public class Live : Form {
    protected override bool ShowWithoutActivation { get { return true; } }
    void T(string s) { Text = "Halterio live Forms: " + s; }
    public Live() {
        T("ready");
        StartPosition = FormStartPosition.Manual;
        Location = new Point(120, 120);
        ClientSize = new Size(520, 420);
        KeyPreview = true;
        KeyDown += (s, e) => { if (e.Control && e.KeyCode == Keys.K) T("chord " + e.KeyData); };
        var name = new TextBox { Location = new Point(16, 16), Width = 200, AccessibleName = "Name" };
        var secret = new TextBox { Location = new Point(240, 16), Width = 200,
            AccessibleName = "Secret", UseSystemPasswordChar = true };
        var canvas = new Panel { Location = new Point(16, 60), Size = new Size(300, 120),
            BackColor = Color.LightBlue, AccessibleName = "Canvas" };
        Point from = Point.Empty; bool moved = false, twice = false;
        canvas.MouseDown += (s, e) => { from = e.Location; moved = false; twice = e.Clicks == 2; };
        canvas.MouseMove += (s, e) => { if (e.Button == MouseButtons.Left) moved = true; };
        canvas.MouseUp += (s, e) => { if (e.Button == MouseButtons.Left && !twice)
            T(moved ? "dragged " + (e.X - from.X > 80 ? "right" : "nowhere") :
            "canvas click " + (System.Math.Abs(e.X - 150) + System.Math.Abs(e.Y - 60) < 4 ?
                "center" : e.Location.ToString())); };
        canvas.MouseDoubleClick += (s, e) => T("double");
        var drawn = new ContextMenuStrip();
        drawn.Items.Add("Drawn choice").Click += (s, e) => T("drawn choice");
        canvas.ContextMenuStrip = drawn;
        var panel = new Panel { Location = new Point(330, 60), Size = new Size(170, 120),
            BackColor = Color.Khaki, AccessibleName = "Panel" };
        var classic = new ContextMenu();
        classic.MenuItems.Add("First choice", (s, e) => T("first choice"));
        classic.MenuItems.Add("Second choice", (s, e) => T("second choice"));
        var more = classic.MenuItems.Add("More");
        more.MenuItems.Add("Deep choice", (s, e) => T("deep choice"));
        panel.ContextMenu = classic;
        var list = new ListBox { Location = new Point(16, 200), Size = new Size(200, 120),
            SelectionMode = SelectionMode.MultiExtended, AccessibleName = "Items" };
        list.Items.AddRange(new object[] { "Alpha", "Beta", "Gamma" });
        list.SelectedIndexChanged += (s, e) => T("selected " + list.SelectedItems.Count);
        var carrier = new Label { Location = new Point(240, 210), Size = new Size(240, 60),
            BackColor = Color.LightPink, AccessibleName = "Carrier" };
        carrier.MouseDown += (s, e) =>
            T("carried " + carrier.DoDragDrop("text", DragDropEffects.Copy));
        Controls.AddRange(new Control[] { name, secret, canvas, panel, list, carrier });
    }
}
'@
[System.Windows.Forms.Application]::Run((New-Object Live))
"#;

const WPF: &str = r#"
Add-Type -AssemblyName PresentationFramework, PresentationCore, WindowsBase
$x = @'
<Window xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation" Title="Halterio live WPF: ready"
  ShowActivated="False" Left="60" Top="60" Width="420" Height="360">
  <StackPanel Margin="12">
    <TextBox Name="field" AutomationProperties.Name="Name" Height="28"/>
    <PasswordBox Name="secret" AutomationProperties.Name="Secret" Height="28" Margin="0,8"/>
    <Button Name="greet" Height="32">Greet</Button>
    <Label Name="canvas" AutomationProperties.Name="Canvas" Background="LightBlue" Height="120" Margin="0,8">spot</Label>
  </StackPanel>
</Window>
'@
$w = [Windows.Markup.XamlReader]::Parse($x)
$w.FindName('greet').Add_Click({ $w.Title = 'Halterio live WPF: hello ' + $w.FindName('field').Text })
$w.FindName('canvas').Add_MouseUp({ $w.Title = 'Halterio live WPF: canvas click' })
$w.Add_PreviewKeyDown({ if ($_.Key -eq 'K') { $w.Title = 'Halterio live WPF: chord ' + [Windows.Input.Keyboard]::Modifiers } })
[void]$w.ShowDialog()
"#;

const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>Halterio live page: ready</title>
<style>body{font:16px sans-serif}canvas{background:#cde;display:block}</style>
<label>Name <input id=i></label> <label>Secret <input id=p type=password></label>
<button id=b>Greet</button> <label>Size <select id=z><option>Small<option>Large</select></label> <canvas id=c width=300 height=120 role=img aria-label=Canvas></canvas>
<div id=s role=region aria-label=Long tabindex=0 style="height:90px;overflow:auto"><div style="height:1500px">long text</div></div>
<script>const t=s=>document.title='Halterio live page: '+s;
b.onclick=()=>t('hello '+i.value);b.ondblclick=()=>t('double');
c.onclick=e=>t('canvas click'+(e.ctrlKey?' ctrl':''));
let x=0;c.onpointerdown=e=>x=e.clientX;c.onpointerup=e=>{if(e.clientX-x>80)setTimeout(()=>t('dragged right'),30)};
c.oncontextmenu=e=>{e.preventDefault();t('context')};
z.onchange=()=>t('size '+z.value);p.oninput=()=>t('LEAKED');s.onscroll=()=>t('scrolled');
onkeydown=e=>{if(e.key==='k'&&e.ctrlKey){e.preventDefault();t('chord')}};</script>"#;

struct Live {
    apps: WinApps,
    app: AppRef,
    window: HWND,
    process: Option<std::process::Child>,
}

impl Live {
    fn script(source: &str, title: &str) -> Live {
        let process = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", source])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        Live::find(title, Some(process))
    }

    /// Edge with the test page, in a profile of its own.
    fn edge() -> Live {
        let dir = std::env::temp_dir().join("halterio-live-edge");
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("page.html");
        std::fs::write(&page, PAGE).unwrap();
        // Minimized from the start, so it never covers the user's work.
        Command::new("cmd")
            .args(["/c", "start", "", "/min", "msedge"])
            .arg(format!("--user-data-dir={}", dir.join("profile").display()))
            .args(["--no-first-run", "--no-default-browser-check"])
            .arg(format!(
                "--app=file:///{}",
                page.display().to_string().replace('\\', "/")
            ))
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .unwrap();
        let live = Live::find("Halterio live page", None);
        // Behind everything from the first moment: the page is drawn for the
        // first time when it is looked at.
        // SAFETY: a plain window call.
        unsafe { ShowWindowAsync(live.window, SW_SHOWNOACTIVATE) };
        std::thread::sleep(Duration::from_millis(400));
        live.send_to_bottom();
        live
    }

    fn find(title: &str, process: Option<std::process::Child>) -> Live {
        let started = Instant::now();
        let found = loop {
            let found = app_windows()
                .into_iter()
                .find(|w| window_title(w.hwnd).is_some_and(|t| t.starts_with(title)));
            if let Some(found) = found {
                break found;
            }
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "{title} never opened"
            );
            std::thread::sleep(Duration::from_millis(200));
        };
        Live {
            apps: WinApps::new(),
            app: AppRef {
                target: app_for_pid(found.pid),
                pid: found.pid as i32,
            },
            window: found.hwnd,
            process,
        }
    }

    fn look(&self) -> Snapshot {
        std::thread::sleep(Duration::from_millis(400));
        self.assert_behind();
        let snapshot = self.apps.snapshot(&self.app, None).unwrap();
        println!("{}", render_tree(&snapshot.nodes, snapshot.omitted));
        if let Ok(pixels) = &snapshot.pixels {
            let png = super::super::pixels::encode_png(pixels).unwrap();
            let name = std::thread::current()
                .name()
                .and_then(|name| name.rsplit("::").next().map(str::to_owned))
                .unwrap_or_default();
            println!("blank image: {}", windows_capture::blank(pixels));
            std::fs::write(
                std::env::temp_dir().join(format!("halterio-{name}.png")),
                png,
            )
            .unwrap();
        }
        snapshot
    }

    fn send_to_bottom(&self) {
        // SAFETY: a plain window call.
        unsafe {
            SetWindowPos(
                self.window,
                HWND_BOTTOM,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    /// How much of the window other windows hide, by a grid of points.
    fn print_cover(&self) {
        let _dpi = DpiScope::enter();
        let rect = window_rect(self.window).unwrap();
        let hidden = (0..100)
            .filter(|i| {
                let at = POINT {
                    x: rect.left + (rect.right - rect.left) * (2 * (i % 10) + 1) / 20,
                    y: rect.top + (rect.bottom - rect.top) * (2 * (i / 10) + 1) / 20,
                };
                // SAFETY: plain window queries.
                let top = unsafe {
                    GetAncestor(
                        windows_sys::Win32::UI::WindowsAndMessaging::WindowFromPoint(at),
                        GA_ROOT,
                    )
                };
                top != self.window
            })
            .count();
        println!("covered by other windows: {hidden}%");
    }

    /// How many windows with something to see it is above of.
    fn windows_under(&self) -> usize {
        let mut under = 0;
        // SAFETY: plain window queries.
        unsafe {
            let mut next = GetWindow(self.window, GW_HWNDNEXT);
            while !next.is_null() {
                under += (IsWindowVisible(next) != 0
                    && !minimized(next)
                    && window_pid(next) != window_pid(self.window)
                    && window_title(next).is_some_and(|t| !t.is_empty()))
                    as usize;
                next = GetWindow(next, GW_HWNDNEXT);
            }
        }
        under
    }

    fn assert_behind(&self) {
        // SAFETY: plain window queries.
        unsafe {
            // Lifted for its open menu: over the others, but not to be seen.
            let style = GetWindowLongPtrW(self.window, GWL_EXSTYLE) as u32;
            let unseen = WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT;
            if style & unseen == unseen {
                return;
            }
            let front = GetForegroundWindow();
            // On a desktop of its own there is no window of the user's.
            if front.is_null() {
                return;
            }
            assert_ne!(front, self.window, "the window came to the front");
            let mut above = GetWindow(self.window, GW_HWNDPREV);
            while !above.is_null() && above != front {
                above = GetWindow(above, GW_HWNDPREV);
            }
            assert!(!above.is_null(), "the window rose above the one in front");
        }
        let under = self.windows_under();
        assert!(under < 8, "the window rose above {under} others");
    }

    fn index(snapshot: &Snapshot, label: &str) -> usize {
        let find = |text: bool| {
            snapshot
                .nodes
                .iter()
                .position(|n| n.label.starts_with(label) && (n.role == "text") == text)
        };
        find(false)
            .or_else(|| find(true))
            .unwrap_or_else(|| panic!("no element \"{label}\""))
    }

    /// As the engine does it: the accessibility action, then pointer input.
    fn click(&self, snapshot: &Snapshot, label: &str, button: MouseButton, clicks: u8) {
        let index = Self::index(snapshot, label);
        let tried = self.apps.perform(
            &self.app,
            Step::Click {
                element: &snapshot.elements[index],
                button,
                clicks,
            },
        );
        match tried {
            Err(error) if error.downcast_ref::<Foreground>().is_some() => self.pointer(
                snapshot,
                Pointer::Click {
                    at: Place::Element(index),
                    button,
                    clicks,
                    modifiers: &[],
                },
            ),
            tried => {
                let how = tried.unwrap().how;
                println!("> {label}: {how}; above {} windows", self.windows_under());
                assert!(!how.contains("to the front"), "{how}");
            }
        }
    }

    fn pointer(&self, snapshot: &Snapshot, input: Pointer<'_>) {
        self.try_pointer(snapshot, input).unwrap();
    }

    fn try_pointer(&self, snapshot: &Snapshot, input: Pointer<'_>) -> anyhow::Result<()> {
        let cursor = || {
            let mut at = POINT::default();
            // SAFETY: writes one point.
            unsafe { GetCursorPos(&mut at) };
            (at.x, at.y)
        };
        let before = cursor();
        let done = self.apps.pointer(&self.app, snapshot, &input).unwrap();
        println!(
            "> {done:?}; above {} windows; cursor {before:?} -> {:?}",
            self.windows_under(),
            cursor()
        );
        self.assert_behind();
        let how = done?.how;
        assert!(!how.contains("to the front"), "{how}");
        Ok(())
    }

    fn perform(&self, step: Step<'_>) -> anyhow::Result<Performed> {
        let done = self.apps.perform(&self.app, step);
        println!("> {done:?}; above {} windows", self.windows_under());
        done
    }

    /// Bring the window to the front as an app that barges in does. How long
    /// it stays there.
    fn barge_in(&self) -> Duration {
        // SAFETY: one zeroed mouse event and plain window calls.
        unsafe {
            let nothing: INPUT = std::mem::zeroed();
            SendInput(1, &nothing, size_of::<INPUT>() as i32);
            SetForegroundWindow(self.window);
            let started = Instant::now();
            while GetForegroundWindow() == self.window && started.elapsed() < Duration::from_secs(2)
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            started.elapsed()
        }
    }

    fn chord(&self, chord: &str) -> anyhow::Result<Performed> {
        self.perform(Step::Key {
            chord: &Chord::parse(chord).unwrap(),
        })
    }

    /// Wait until the title ends in `what`.
    fn says(&self, what: &str) {
        let started = Instant::now();
        loop {
            let title = window_title(self.window).unwrap_or_default();
            if title.contains(what) {
                println!("= {title}");
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "wanted \"{what}\", the title is \"{title}\""
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        self.assert_behind();
    }

    /// Across the element, left to right.
    fn drag_across(&self, snapshot: &Snapshot, label: &str) -> anyhow::Result<()> {
        let info = WindowInfo::of(snapshot).unwrap();
        let bounds = info.bounds[Self::index(snapshot, label)].unwrap();
        let at = |part: f64| {
            let x = bounds.left as f64 + (bounds.right - bounds.left) as f64 * part;
            let y = (bounds.top + bounds.bottom) as f64 / 2.0;
            Place::Point {
                fx: (x - info.frame.left as f64) / (info.frame.right - info.frame.left) as f64,
                fy: (y - info.frame.top as f64) / (info.frame.bottom - info.frame.top) as f64,
            }
        };
        self.try_pointer(
            snapshot,
            Pointer::Drag {
                from: at(0.2),
                to: at(0.8),
            },
        )
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = post(self.window, WM_CLOSE, 0, 0);
        if let Some(mut process) = self.process.take() {
            std::thread::sleep(Duration::from_millis(500));
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

#[test]
#[ignore = "opens a window on the desktop"]
fn forms_in_the_background() {
    let live = Live::script(FORMS, "Halterio live Forms");
    live.send_to_bottom();
    let seen = live.look();
    live.print_cover();
    live.click(&seen, "Canvas", MouseButton::Left, 1);
    live.says("canvas click center");
    live.click(&seen, "Canvas", MouseButton::Left, 2);
    live.says("double");
    live.drag_across(&seen, "Canvas").unwrap();
    live.says("dragged right");
    live.chord("ctrl+k").unwrap();
    live.says("chord K, Control");

    // A system drag-and-drop would follow the user's pointer: called off.
    let refused = live.drag_across(&seen, "Carrier").unwrap_err();
    assert!(refused.downcast_ref::<Foreground>().is_some(), "{refused}");
    live.says("carried None");

    // The two kinds of context menu, listed and chosen from.
    live.click(&seen, "Canvas", MouseButton::Right, 1);
    let menu = live.look();
    live.click(&menu, "Drawn choice", MouseButton::Left, 1);
    live.says("drawn choice");
    live.click(&seen, "Panel", MouseButton::Right, 1);
    let menu = live.look();
    live.click(&menu, "Second choice", MouseButton::Left, 1);
    live.says("second choice");
    live.click(&seen, "Panel", MouseButton::Right, 1);
    let menu = live.look();
    live.click(&menu, "More", MouseButton::Left, 1);
    let menu = live.look();
    live.click(&menu, "Deep choice", MouseButton::Left, 1);
    live.says("deep choice");
    for surface in ["Panel", "Canvas"] {
        live.click(&seen, surface, MouseButton::Right, 1);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!windows_popups::open(live.window).is_empty(), "{surface}");
        live.chord("escape").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(windows_popups::open(live.window).is_empty(), "{surface}");
    }

    live.click(&seen, "Alpha", MouseButton::Left, 1);
    live.pointer(
        &seen,
        Pointer::Click {
            at: Place::Element(Live::index(&seen, "Gamma")),
            button: MouseButton::Left,
            clicks: 1,
            modifiers: &[Modifier::Ctrl],
        },
    );
    live.says("selected 2");

    live.click(&seen, "Name", MouseButton::Left, 1);
    live.perform(Step::Type { text: "Ada" }).unwrap();
    let seen = live.look();
    assert_eq!(
        seen.nodes[Live::index(&seen, "Name")].value.as_deref(),
        Some("Ada")
    );
    live.click(&seen, "Secret", MouseButton::Left, 1);
    let refused = live.perform(Step::Type { text: "x" }).unwrap_err();
    assert!(refused.downcast_ref::<SecureField>().is_some(), "{refused}");

    // A minimized window is brought back behind the others.
    // SAFETY: a plain window call.
    unsafe { ShowWindowAsync(live.window, SW_SHOWMINNOACTIVE) };
    std::thread::sleep(Duration::from_millis(600));
    assert!(minimized(live.window));
    let seen = live.look();
    assert!(!minimized(live.window));
    live.print_cover();
    assert!(seen.pixels.is_ok_and(|p| !windows_capture::blank(&p)));
}

/// An app that comes forward a while after a step is put back at once, and
/// typing still lands in the field it was in.
#[test]
#[ignore = "opens Edge with a profile of its own"]
fn the_user_keeps_the_front() {
    let live = Live::edge();
    let seen = live.look();
    live.click(&seen, "Name", MouseButton::Left, 1);
    live.perform(Step::Type { text: "Ada" }).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let took = live.barge_in();
    println!(
        "in front for {took:?}, focus {:?}",
        thread_focus(live.window)
    );
    assert!(took < Duration::from_millis(100), "{took:?}");
    live.perform(Step::Type { text: " L" }).unwrap();
    let typed = live.look();
    assert_eq!(
        typed.nodes[Live::index(&typed, "Name")].value.as_deref(),
        Some("Ada L")
    );
}

/// While a covered window is lifted, input reaches it and the screen looks the
/// same; after that it is back where it was.
#[test]
#[ignore = "opens a window on the desktop"]
fn a_lifted_window_is_not_seen() {
    use windows_sys::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
    let cover = Live::script(WPF, "Halterio live WPF");
    let live = Live::script(FORMS, "Halterio live Forms");
    let _dpi = DpiScope::enter();
    let rect = window_rect(live.window).unwrap();
    // SAFETY: a plain window call.
    unsafe {
        SetWindowPos(
            cover.window,
            null_mut(),
            rect.left - 20,
            rect.top - 20,
            rect.right - rect.left + 40,
            rect.bottom - rect.top + 40,
            SWP_NOACTIVATE,
        )
    };
    live.send_to_bottom();
    std::thread::sleep(Duration::from_millis(300));
    let points: Vec<POINT> = (0..256)
        .map(|i| POINT {
            x: rect.left + (rect.right - rect.left) * (2 * (i % 16) + 1) / 32,
            y: rect.top + (rect.bottom - rect.top) * (2 * (i / 16) + 1) / 32,
        })
        .collect();
    let screen = || -> Vec<u32> {
        // SAFETY: reads pixels of the screen's own device context.
        unsafe {
            let dc = GetDC(null_mut());
            let colors = points.iter().map(|at| GetPixel(dc, at.x, at.y)).collect();
            ReleaseDC(null_mut(), dc);
            colors
        }
    };
    let place = || {
        // SAFETY: plain window queries.
        unsafe {
            let above = GetWindow(
                live.window,
                windows_sys::Win32::UI::WindowsAndMessaging::GW_HWNDPREV,
            );
            (above, GetWindowLongPtrW(live.window, GWL_EXSTYLE))
        }
    };
    let far = |a: &[u32], b: &[u32]| {
        a.iter()
            .zip(b)
            .filter(|(a, b)| {
                (0..3).any(|c| ((*a >> (8 * c)) & 255).abs_diff((*b >> (8 * c)) & 255) > 3)
            })
            .count()
    };
    let (before, was) = (screen(), place());
    let lifted = Lifted::to_reach(live.window, &points).unwrap();
    // Between the dots the user's own clicks go where they always did.
    let between = POINT {
        x: points[0].x + 12,
        y: points[0].y,
    };
    assert_ne!(super::super::windows_lift::on_top_at(between), live.window);
    assert!(lifted.is_some(), "nothing covered it");
    std::thread::sleep(Duration::from_millis(100));
    let during = screen();
    let reached = points
        .iter()
        .filter(|at| super::super::windows_lift::on_top_at(**at) == live.window)
        .count();
    drop(lifted);
    std::thread::sleep(Duration::from_millis(100));
    let after = screen();
    println!(
        "reached {reached}/256; pixels changed: {} during, {} after",
        far(&before, &during),
        far(&before, &after)
    );
    assert!(reached > 240);
    assert_eq!(place(), was);
}

#[test]
#[ignore = "opens a window on the desktop"]
fn wpf_in_the_background() {
    let live = Live::script(WPF, "Halterio live WPF");
    live.send_to_bottom();
    let seen = live.look();
    live.print_cover();
    live.click(&seen, "Name", MouseButton::Left, 1);
    live.perform(Step::Type { text: "Ada" }).unwrap();
    live.perform(Step::Type { text: " L" }).unwrap();
    live.click(&seen, "Greet", MouseButton::Left, 1);
    live.says("hello Ada L");
    // The only input WPF would take there moves the user's pointer.
    let refused = live
        .try_pointer(
            &seen,
            Pointer::Click {
                at: Place::Element(Live::index(&seen, "Canvas")),
                button: MouseButton::Left,
                clicks: 1,
                modifiers: &[],
            },
        )
        .unwrap_err();
    assert!(refused.downcast_ref::<Foreground>().is_some(), "{refused}");
    live.chord("ctrl+k").unwrap();
    live.says("chord Control");
    live.click(&seen, "Secret", MouseButton::Left, 1);
    let refused = live.perform(Step::Type { text: "x" }).unwrap_err();
    assert!(refused.downcast_ref::<SecureField>().is_some(), "{refused}");
}

#[test]
#[ignore = "opens Edge with a profile of its own"]
fn edge_behind_other_windows() {
    let live = Live::edge();
    let seen = live.look();
    live.print_cover();
    // A list opens before anything else had the focus, too.
    live.click(&seen, "Size", MouseButton::Left, 1);
    let open = live.look();
    live.click(&open, "Large", MouseButton::Left, 1);
    live.says("size Large");
    live.click(&seen, "Name", MouseButton::Left, 1);
    live.perform(Step::Type { text: "Ada" }).unwrap();
    let typed = live.look();
    assert_eq!(
        typed.nodes[Live::index(&typed, "Name")].value.as_deref(),
        Some("Ada")
    );
    live.click(&seen, "Greet", MouseButton::Left, 1);
    live.says("hello Ada");
    live.click(&seen, "Canvas", MouseButton::Left, 1);
    live.says("canvas click");
    live.click(&seen, "Size", MouseButton::Left, 1);
    let open = live.look();
    live.click(&open, "Small", MouseButton::Left, 1);
    live.says("size Small");
    live.pointer(
        &seen,
        Pointer::Click {
            at: Place::Element(Live::index(&seen, "Canvas")),
            button: MouseButton::Left,
            clicks: 1,
            modifiers: &[Modifier::Ctrl],
        },
    );
    live.says("canvas click ctrl");
    live.drag_across(&seen, "Canvas").unwrap();
    live.says("dragged right");
    live.click(&seen, "Canvas", MouseButton::Right, 1);
    live.says("context");
    live.chord("ctrl+k").unwrap();
    live.says("chord");
    let long = Live::index(&seen, "Long");
    live.perform(Step::Scroll {
        element: &seen.elements[long],
        direction: ScrollDirection::Down,
        amount: 1,
    })
    .unwrap();
    live.says("scrolled");
    live.click(&seen, "Secret", MouseButton::Left, 1);
    std::thread::sleep(Duration::from_millis(300));
    let refused = live.perform(Step::Type { text: "x" }).unwrap_err();
    assert!(refused.downcast_ref::<SecureField>().is_some(), "{refused}");
    std::thread::sleep(Duration::from_millis(300));
    let title = window_title(live.window).unwrap_or_default();
    assert!(!title.contains("LEAKED"), "{title}");
}
