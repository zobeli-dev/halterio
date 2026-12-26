//! The Design surface in a real shell, with a sample checkout
//! (`examples/design-fixture/`, copied to a temp folder) served by the
//! fixture's local asset source instead of the engine's `ReadDesignAsset`.
//! Synthetic chat data, no engine. Writes captures to the first argument
//! (default /tmp/halterio-design-captures): the landing design at Fit and
//! Mobile, the picker, a live reload after the file changes, and the view's
//! own snapshots (viewport and full page), comment mode (a picked element's
//! comment box, then the comment staged on the composer) and agents'
//! `design_screenshot` requests: for another chat whose pane isn't on screen
//! (`agent-*.png`, the images an agent gets back), for the chat on screen,
//! and for a chat with no design. Then D4/D6: the `@tweak` strip (a slider
//! dragged live, then saved into the file, a preset colour), an in-place text
//! edit written back to the file and one across markup staged as a comment,
//! the overflow menu, PNG/PDF exports (`export-landing-*`), Implement this
//! and the `/design-canvas` command. Then D5, the project canvas (`canvas-*`):
//! project A's board (listed frames incl. a mobile variant, a group and an
//! auto-placed unlisted design), zoomed in, a frame dragged with real pointer
//! events and the resulting `designs/canvas.json` asserted, the frame menu,
//! Add viewport, Remove from canvas (a `hidden` entry), a frame comment, Fit
//! all, the pane expanded, an agent's edit to canvas.json live-reloaded, a
//! second chat of the same project showing the same canvas, double-click →
//! Page mode, and project B (`examples/design-fixture-ledger/`) with its own
//! canvas. HALTERIO_PALETTE_LIGHT switches to the light appearance;
//! HALTERIO_DESIGN_EMPTY captures a checkout with no designs/ folder instead;
//! HALTERIO_DESIGN_CANVAS_ONLY skips to the canvas steps; HALTERIO_SIMPLE_UI shows the
//! simpler interface's toolbar (the first captures only: later steps press its buttons). Captures use
//! `screencapture` on macOS, the screen under the window on Windows (keep it
//! in front and the screen unlocked), and `xdotool` + ImageMagick's `import`
//! on Linux (HALTERIO_DESIGN_CAPTURE_WINDOW picks the window).
use base64::Engine as _;
use gpui::{AppContext, AsyncApp, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_ui::design::{BridgeMessage, DesignEvent, DesignMode, Viewport};
use halterio_ui::*;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

async fn pause(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

/// Draw and present a frame now. A window that can't become active (a
/// fixture started from a terminal) may get no display-link frames, and the
/// native page is placed when a frame is presented.
fn present(window: gpui::WindowHandle<shell::Shell>, cx: &mut AsyncApp) {
    let _ = gpui::AnyWindowHandle::from(window).update(cx, |_, w, cx| {
        w.refresh();
        let arena = w.draw(cx);
        w.present_if_needed();
        arena.clear();
    });
}

async fn capture(directory: &Path, name: &str, cx: &mut AsyncApp) -> anyhow::Result<()> {
    let path = directory.join(format!("{name}.png"));
    #[cfg(not(windows))]
    let _ = &cx;
    #[cfg(target_os = "macos")]
    let status = {
        let app = objc2_app_kit::NSApplication::sharedApplication(
            objc2::MainThreadMarker::new().unwrap(),
        );
        let window = app
            .keyWindow()
            .or_else(|| app.mainWindow())
            .or_else(|| app.windows().iter().find(|window| window.isVisible()))
            .ok_or_else(|| anyhow::anyhow!("fixture window is not available"))?;
        std::process::Command::new("/usr/sbin/screencapture")
            .args(["-x", "-o", "-l", &window.windowNumber().to_string()])
            .arg(&path)
            .status()?
    };
    // The window's own content, composited page included
    // (PW_RENDERFULLCONTENT), whatever is in front of it.
    #[cfg(windows)]
    let status = {
        let (hwnd, width, height) = windows_fixture_window()?;
        let script = format!(
            "Add-Type -AssemblyName System.Drawing; \
             Add-Type -Name Win -Namespace Fixture -MemberDefinition '[DllImport(\"user32.dll\")] public static extern bool SetProcessDPIAware(); [DllImport(\"user32.dll\")] public static extern bool PrintWindow(System.IntPtr hwnd, System.IntPtr hdc, uint flags);'; \
             [Fixture.Win]::SetProcessDPIAware() | Out-Null; \
             $bitmap = New-Object System.Drawing.Bitmap {width}, {height}; \
             $graphics = [System.Drawing.Graphics]::FromImage($bitmap); \
             $hdc = $graphics.GetHdc(); \
             $ok = [Fixture.Win]::PrintWindow([System.IntPtr]{hwnd}, $hdc, 2); \
             $graphics.ReleaseHdc($hdc); \
             if (-not $ok) {{ exit 1 }}; \
             $bitmap.Save('{}', [System.Drawing.Imaging.ImageFormat]::Png)",
            path.display().to_string().replace('\'', "''")
        );
        // PrintWindow waits on this window's thread: keep it running.
        let mut child = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .spawn()?;
        loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            pause(cx, 50).await;
        }
    };
    #[cfg(target_os = "linux")]
    let status = {
        let id = std::env::var("HALTERIO_DESIGN_CAPTURE_WINDOW").or_else(|_| {
            let windows = std::process::Command::new("xdotool")
                .args([
                    "search",
                    "--onlyvisible",
                    "--pid",
                    &std::process::id().to_string(),
                ])
                .output()?;
            String::from_utf8(windows.stdout)
                .ok()
                .and_then(|out| out.lines().next().map(str::to_owned))
                .ok_or_else(|| anyhow::anyhow!("fixture window not visible"))
        })?;
        std::process::Command::new("import")
            .args(["-window", &id])
            .arg(&path)
            .status()?
    };
    anyhow::ensure!(status.success(), "screenshot capture failed");
    eprintln!("captured {}", path.display());
    Ok(())
}

/// The fixture's window and its size in physical pixels.
#[cfg(windows)]
fn windows_fixture_window() -> anyhow::Result<(isize, i32, i32)> {
    use windows::Win32::{
        Foundation::{HWND, LPARAM, RECT},
        UI::WindowsAndMessaging::{
            EnumWindows, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
        },
    };
    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> windows::core::BOOL {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == std::process::id() && unsafe { IsWindowVisible(hwnd) }.as_bool() {
            unsafe { *(found.0 as *mut HWND) = hwnd };
            return false.into();
        }
        true.into()
    }
    let mut found = HWND::default();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut HWND as isize));
    }
    anyhow::ensure!(!found.is_invalid(), "fixture window is not available");
    let mut rect = RECT::default();
    unsafe { GetWindowRect(found, &mut rect)? };
    Ok((
        found.0 as isize,
        rect.right - rect.left,
        rect.bottom - rect.top,
    ))
}

/// A fixture launched from a terminal may not be allowed to activate; put
/// its window in front anyway so it keeps drawing (occluded windows don't).
fn bring_to_front() {
    #[cfg(target_os = "macos")]
    {
        let app = objc2_app_kit::NSApplication::sharedApplication(
            objc2::MainThreadMarker::new().unwrap(),
        );
        for window in app.windows().iter() {
            window.orderFrontRegardless();
        }
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn mouse(window: gpui::WindowHandle<shell::Shell>, cx: &mut AsyncApp, event: gpui::PlatformInput) {
    let _ = gpui::AnyWindowHandle::from(window).update(cx, |_, w, cx| {
        w.dispatch_event(event, cx);
    });
}

fn down(
    position: gpui::Point<gpui::Pixels>,
    button: gpui::MouseButton,
    click_count: usize,
) -> gpui::PlatformInput {
    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
        button,
        position,
        modifiers: Default::default(),
        click_count,
        first_mouse: false,
    })
}

fn up(
    position: gpui::Point<gpui::Pixels>,
    button: gpui::MouseButton,
    click_count: usize,
) -> gpui::PlatformInput {
    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
        button,
        position,
        modifiers: Default::default(),
        click_count,
    })
}

fn drag_to(position: gpui::Point<gpui::Pixels>) -> gpui::PlatformInput {
    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
        position,
        pressed_button: Some(gpui::MouseButton::Left),
        modifiers: Default::default(),
    })
}

/// Wait until every frame in view has its thumbnail.
async fn wait_thumbnails(
    window: gpui::WindowHandle<shell::Shell>,
    cx: &mut AsyncApp,
    what: &str,
) -> anyhow::Result<()> {
    for _ in 0..600 {
        let pending = window.update(cx, |shell, _, cx| shell.fixture_canvas_pending(cx))?;
        if pending == 0 {
            pause(cx, 400).await;
            return Ok(());
        }
        pause(cx, 100).await;
    }
    anyhow::bail!("timed out waiting for {what}'s thumbnails")
}

async fn wait_file(
    cx: &mut AsyncApp,
    file: &Path,
    what: &str,
    ok: impl Fn(&str) -> bool,
) -> anyhow::Result<String> {
    for _ in 0..80 {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        if ok(&text) {
            return Ok(text);
        }
        pause(cx, 100).await;
    }
    anyhow::bail!(
        "timed out waiting for {what}: {}",
        std::fs::read_to_string(file).unwrap_or_default()
    )
}

/// D5: the project canvas.
async fn canvas_steps(
    window: gpui::WindowHandle<shell::Shell>,
    state: gpui::Entity<state::AppState>,
    checkout: &Path,
    ledger: &Path,
    output: &Path,
    theme: &str,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    let canvas_file = checkout.join("designs/canvas.json");
    let original = std::fs::read_to_string(&canvas_file)?;
    // The board wants room: the sidebar goes.
    window.update(cx, |shell, _, cx| shell.fixture_collapse_sidebar(cx))?;
    pause(cx, 600).await;
    window.update(cx, |shell, _, cx| shell.fixture_design_canvas(true, cx))?;
    wait_thumbnails(window, cx, "project A").await?;
    let frames = window.update(cx, |shell, _, cx| shell.fixture_canvas_frames(cx))?;
    eprintln!(
        "project A frames: {:?}",
        frames
            .iter()
            .map(|f| format!("{} {}", f.0, f.2))
            .collect::<Vec<_>>()
    );
    let ids: Vec<&str> = frames.iter().map(|f| f.0.as_str()).collect();
    anyhow::ensure!(
        ids == [
            "landing-desktop",
            "landing-mobile",
            "pricing-desktop",
            "onboarding-desktop",
            "onboarding-mobile",
            "settings-desktop"
        ],
        "project A's board isn't canvas.json plus the unlisted design: {ids:?}"
    );
    anyhow::ensure!(
        frames.iter().all(|f| f.3),
        "not every thumbnail rendered: {frames:?}"
    );
    anyhow::ensure!(
        std::fs::read_to_string(&canvas_file)? == original,
        "opening the canvas wrote canvas.json"
    );
    capture(output, &format!("canvas-project-a-{theme}"), cx).await?;
    // No native page under the board: toasts keep their frost here.
    cx.update(|cx| toast::info(cx, "Toasts over the canvas keep the frost"));
    pause(cx, 700).await;
    capture(output, &format!("canvas-toast-{theme}"), cx).await?;

    // Zoomed in on the landing frames.
    window.update(cx, |shell, _, cx| {
        shell.fixture_canvas_zoom(0.33, Some("landing-desktop"), cx)
    })?;
    pause(cx, 300).await;
    wait_thumbnails(window, cx, "the zoomed view").await?;
    capture(output, &format!("canvas-zoomed-{theme}"), cx).await?;

    // Drag the pricing frame by its label with real pointer events.
    window.update(cx, |shell, _, cx| shell.fixture_canvas_fit(cx))?;
    pause(cx, 400).await;
    let (_, label) = window
        .update(cx, |shell, _, cx| {
            shell.fixture_canvas_frame_point("pricing-desktop", cx)
        })?
        .ok_or_else(|| anyhow::anyhow!("pricing-desktop isn't on screen"))?;
    let (_, _, zoom) = window
        .update(cx, |shell, _, cx| shell.fixture_canvas_camera(cx))?
        .unwrap_or((0.0, 0.0, 1.0));
    mouse(window, cx, down(label, gpui::MouseButton::Left, 1));
    pause(cx, 60).await;
    for step in 1..=6 {
        let t = step as f32 / 6.0;
        mouse(
            window,
            cx,
            drag_to(gpui::point(
                label.x + gpui::px(48.0 * t),
                label.y + gpui::px(32.0 * t),
            )),
        );
        pause(cx, 40).await;
    }
    pause(cx, 200).await;
    capture(output, &format!("canvas-dragging-{theme}"), cx).await?;
    let end = gpui::point(label.x + gpui::px(48.0), label.y + gpui::px(32.0));
    mouse(window, cx, up(end, gpui::MouseButton::Left, 1));
    let moved = wait_file(cx, &canvas_file, "the move to be saved", |text| {
        text != original
    })
    .await?;
    eprintln!("canvas.json after the drag:\n{moved}");
    let expected_x = ((2112.0 + 48.0 / zoom) / 8.0).round() * 8.0;
    let expected_y = ((32.0 / zoom) / 8.0).round() * 8.0;
    let line = moved
        .lines()
        .find(|l| l.contains("\"pricing-desktop\""))
        .unwrap_or_default()
        .to_string();
    anyhow::ensure!(
        line.contains(&format!("\"x\": {expected_x}, \"y\": {expected_y}")),
        "pricing-desktop didn't land on the snap grid at ({expected_x}, {expected_y}): {line}"
    );
    anyhow::ensure!(moved.contains(r#"{"id": "settings-desktop", "path": "designs/settings.html", "viewport": "desktop", "x": -64, "y": 2704}"#), "the auto-placed design wasn't pinned where it was");
    anyhow::ensure!(
        moved.contains(
            r#""groups": [
    {"id": "onboarding", "label": "Onboarding""#
        ),
        "the group was lost"
    );
    anyhow::ensure!(
        window
            .update(cx, |shell, _, cx| shell.fixture_canvas_selection(cx))?
            .as_deref()
            == Some("pricing-desktop"),
        "the dragged frame isn't selected"
    );
    pause(cx, 400).await;
    capture(output, &format!("canvas-dragged-{theme}"), cx).await?;

    // The frame menu, by right-click.
    let (center, _) = window
        .update(cx, |shell, _, cx| {
            shell.fixture_canvas_frame_point("landing-mobile", cx)
        })?
        .ok_or_else(|| anyhow::anyhow!("landing-mobile isn't on screen"))?;
    mouse(window, cx, down(center, gpui::MouseButton::Right, 1));
    mouse(window, cx, up(center, gpui::MouseButton::Right, 1));
    pause(cx, 500).await;
    anyhow::ensure!(
        window.update(cx, |shell, _, _| shell.fixture_canvas_menu_open())?,
        "right-click didn't open the frame menu"
    );
    capture(output, &format!("canvas-menu-{theme}"), cx).await?;

    // Add viewport → Tablet for pricing, beside it.
    window.update(cx, |shell, window, cx| {
        shell.fixture_canvas_action("tablet", "pricing-desktop", window, cx)
    })?;
    let added = wait_file(cx, &canvas_file, "the tablet frame", |text| {
        text.contains("\"pricing-tablet\"")
    })
    .await?;
    let tablet = added
        .lines()
        .find(|l| l.contains("\"pricing-tablet\""))
        .unwrap_or_default();
    eprintln!("added: {}", tablet.trim());
    anyhow::ensure!(
        tablet.contains(r#""viewport": "tablet""#),
        "the new frame isn't a tablet frame: {tablet}"
    );
    // Remove the settings design: a hidden entry, the file stays.
    window.update(cx, |shell, window, cx| {
        shell.fixture_canvas_action("remove", "settings-desktop", window, cx)
    })?;
    let removed = wait_file(cx, &canvas_file, "the hidden entry", |text| {
        text.contains(
            r#"{"id": "settings-desktop", "path": "designs/settings.html", "hidden": true}"#,
        )
    })
    .await?;
    anyhow::ensure!(
        checkout.join("designs/settings.html").exists(),
        "Remove from canvas deleted the file"
    );
    eprintln!("canvas.json after add + remove:\n{removed}");
    window.update(cx, |shell, _, cx| shell.fixture_canvas_fit(cx))?;
    wait_thumbnails(window, cx, "the tablet frame").await?;
    capture(output, &format!("canvas-added-removed-{theme}"), cx).await?;

    // A comment on a whole frame, staged on the composer.
    window.update(cx, |shell, window, cx| {
        shell.fixture_canvas_action("comment", "landing-mobile", window, cx)
    })?;
    pause(cx, 300).await;
    window.update(cx, |shell, _, cx| {
        shell.fixture_design_comment(
            "The hero is too tall on phones; show the first card above the fold.",
            false,
            cx,
        )
    })?;
    pause(cx, 400).await;
    capture(output, &format!("canvas-comment-{theme}"), cx).await?;
    window.update(cx, |shell, _, cx| {
        shell.fixture_design_comment(
            "The hero is too tall on phones; show the first card above the fold.",
            true,
            cx,
        )
    })?;
    pause(cx, 300).await;
    let staged = state.read_with(cx, |s, _| s.review_comments("design-fixture").to_vec());
    let frame_comment = staged
        .iter()
        .find(|c| c.body.contains("too tall on phones"))
        .map(|c| c.location());
    anyhow::ensure!(
        frame_comment.as_deref() == Some("designs/landing.html › body (whole page, mobile 390 px)"),
        "the frame comment cites {frame_comment:?}"
    );

    // Fit all, zoomed out, and the pane expanded.
    window.update(cx, |shell, _, cx| shell.fixture_canvas_fit(cx))?;
    pause(cx, 400).await;
    capture(output, &format!("canvas-fit-all-{theme}"), cx).await?;
    window.update(cx, |shell, _, cx| shell.fixture_toggle_pane_expand(cx))?;
    pause(cx, 900).await;
    window.update(cx, |shell, _, cx| shell.fixture_canvas_fit(cx))?;
    wait_thumbnails(window, cx, "the expanded pane").await?;
    capture(output, &format!("canvas-expanded-{theme}"), cx).await?;
    window.update(cx, |shell, _, cx| shell.fixture_toggle_pane_expand(cx))?;
    pause(cx, 900).await;

    // An agent moves a frame in canvas.json: the board follows.
    let current = std::fs::read_to_string(&canvas_file)?;
    let edited = current.replace(r#""id": "landing-desktop", "path": "designs/landing.html", "viewport": "desktop", "x": 0, "y": 0"#, r#""id": "landing-desktop", "path": "designs/landing.html", "viewport": "desktop", "x": -1600, "y": 0"#);
    anyhow::ensure!(edited != current, "landing-desktop's line wasn't found");
    std::fs::write(&canvas_file, edited)?;
    let mut followed = false;
    for _ in 0..50 {
        if window.update(cx, |shell, _, cx| {
            shell.fixture_canvas_frame_position("landing-desktop", cx)
        })? == Some((-1600.0, 0.0))
        {
            followed = true;
            break;
        }
        pause(cx, 100).await;
    }
    anyhow::ensure!(
        followed,
        "the board didn't follow the agent's edit to canvas.json"
    );
    window.update(cx, |shell, _, cx| shell.fixture_canvas_fit(cx))?;
    wait_thumbnails(window, cx, "the agent's arrangement").await?;
    capture(output, &format!("canvas-agent-edit-{theme}"), cx).await?;

    // The project's other chat shows the same canvas (and camera).
    let camera = window.update(cx, |shell, _, cx| shell.fixture_canvas_camera(cx))?;
    let frames_a = window.update(cx, |shell, _, cx| shell.fixture_canvas_frames(cx))?;
    window.update(cx, |shell, _, cx| {
        shell.fixture_open_chat("design-fixture-b", cx)
    })?;
    pause(cx, 600).await;
    window.update(cx, |shell, _, cx| shell.fixture_design_canvas(true, cx))?;
    pause(cx, 600).await;
    let same = window.update(cx, |shell, _, cx| shell.fixture_canvas_frames(cx))?;
    anyhow::ensure!(
        same.iter().map(|f| &f.0).eq(frames_a.iter().map(|f| &f.0))
            && same.iter().any(|f| f.0 == "pricing-tablet"),
        "the other chat's canvas differs: {same:?}"
    );
    anyhow::ensure!(
        window.update(cx, |shell, _, cx| shell.fixture_canvas_camera(cx))? == camera,
        "the other chat's camera differs"
    );
    capture(
        output,
        &format!("canvas-same-project-other-chat-{theme}"),
        cx,
    )
    .await?;
    window.update(cx, |shell, _, cx| {
        shell.fixture_open_chat("design-fixture", cx)
    })?;
    pause(cx, 600).await;

    // Double-click a frame: Page mode on that design, at that viewport.
    let (center, _) = window
        .update(cx, |shell, _, cx| {
            shell.fixture_canvas_frame_point("onboarding-mobile", cx)
        })?
        .ok_or_else(|| anyhow::anyhow!("onboarding-mobile isn't on screen"))?;
    mouse(window, cx, down(center, gpui::MouseButton::Left, 1));
    mouse(window, cx, up(center, gpui::MouseButton::Left, 1));
    pause(cx, 80).await;
    mouse(window, cx, down(center, gpui::MouseButton::Left, 2));
    mouse(window, cx, up(center, gpui::MouseButton::Left, 2));
    pause(cx, 1500).await;
    anyhow::ensure!(
        !window.update(cx, |shell, _, cx| shell.fixture_design_canvas_on(cx))?,
        "double-click didn't switch to Page mode"
    );
    let shown = window.update(cx, |shell, _, cx| {
        shell.fixture_design_on_screen("design-fixture", cx)
    })?;
    anyhow::ensure!(
        shown.as_deref() == Some("designs/onboarding.html"),
        "Page mode shows {shown:?}"
    );
    capture(output, &format!("canvas-double-click-page-{theme}"), cx).await?;

    // Project B: its own canvas.
    window.update(cx, |shell, _, cx| {
        shell.fixture_open_chat("ledger-chat", cx)
    })?;
    pause(cx, 400).await;
    window.update(cx, |shell, window, cx| {
        shell.fixture_open_design(ledger.to_path_buf(), None, None, window, cx)
    })?;
    pause(cx, 400).await;
    window.update(cx, |shell, _, cx| shell.fixture_design_canvas(true, cx))?;
    wait_thumbnails(window, cx, "project B").await?;
    let frames = window.update(cx, |shell, _, cx| shell.fixture_canvas_frames(cx))?;
    let ids: Vec<&str> = frames.iter().map(|f| f.0.as_str()).collect();
    anyhow::ensure!(
        ids == [
            "dashboard-desktop",
            "dashboard-tablet",
            "invoice-desktop",
            "invoice-mobile"
        ],
        "project B's board: {ids:?}"
    );
    capture(output, &format!("canvas-project-b-{theme}"), cx).await?;
    anyhow::ensure!(
        std::fs::read_to_string(ledger.join("designs/canvas.json"))?.contains("\"billing\""),
        "project B's canvas changed"
    );
    Ok(())
}

#[derive(Default)]
struct Seen {
    loads: usize,
    console: Vec<String>,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(std::env::var("RUST_LOG").unwrap_or_else(|_| "warn".into()))
        .init();
    let output = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "/tmp/halterio-design-captures".into()),
    );
    std::fs::create_dir_all(&output)?;
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let checkout = temp.path().join("fieldnotes");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/design-fixture"),
        &checkout,
    )?;
    // A second project with its own designs and canvas.
    let ledger = temp.path().join("ledger");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/design-fixture-ledger"),
        &ledger,
    )?;
    let failure = Arc::new(Mutex::new(None::<String>));
    let result = failure.clone();
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        gpui_tokio::init(cx);
        halterio_editor::init(cx);
        let mut settings = settings::UiSettings::default();
        // The simpler interface's toolbar: one width button, Reload in ⋯.
        settings.simple_ui = std::env::var_os("HALTERIO_SIMPLE_UI").is_some();
        settings::init(settings.clone(), data.clone(), cx);
        let fonts = typography::register_fonts(cx);
        typography::init(settings.ui_font_family.clone(), settings.ui_font_size, settings.terminal_font_family.clone(), settings.terminal_font_size, settings.code_font_family.clone(), settings.code_font_size, fonts, cx);
        theme_library::init(data.clone(), cx);
        let light = std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some();
        appearance::init(if light { appearance::AppearanceMode::Light } else { appearance::AppearanceMode::Dark }, settings.theme_selection, settings.accent, settings.surface, cx);
        history::init(settings.git_history_columns, settings.git_history_column_widths, settings.git_history_column_order, settings.git_history_author_display, cx);
        composer::init(cx, settings.composer_send_behavior);
        terminal::panel::init(cx);
        app_menus::init(cx);
        let path = checkout.to_string_lossy().to_string();
        let ledger_path = ledger.to_string_lossy().to_string();
        let state = cx.new(|_| {
            let mut s = state::AppState::new();
            s.connection = halterio_proto::view::ConnectionStatus::Ready;
            s.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
            s.local_device_id = Some("local".into());
            s.devices = vec![serde_json::from_value(serde_json::json!({"id":"local","name":"This device","platform":std::env::consts::OS,"lastSeenAt":null})).unwrap()];
            s.selected_chat = Some("design-fixture".into());
            s.selected_space = Some("project".into());
            s.auto_selected = true;
            s.chats_synced = true;
            s.spaces_synced = true;
            s.spaces = vec![
                serde_json::from_value(serde_json::json!({"id":"project","deviceId":"local","path":path,"createdAt":"2026-10-25T00:00:00Z"})).unwrap(),
                serde_json::from_value(serde_json::json!({"id":"ledger","deviceId":"local","path":ledger_path,"createdAt":"2026-10-24T00:00:00Z"})).unwrap(),
            ];
            s.chats = vec![
                serde_json::from_value(serde_json::json!({"id":"design-fixture","deviceId":"local","spaceId":"project","cwd":path,"title":"Design the Fieldnotes landing page","archived":false,"createdAt":"2026-10-25T00:00:00Z","config":{"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":null,"sandbox":"workspace-write"}})).unwrap(),
                serde_json::from_value(serde_json::json!({"id":"design-fixture-b","deviceId":"local","spaceId":"project","cwd":path,"title":"Mobile pass on the landing page","archived":false,"createdAt":"2026-10-24T23:00:00Z","config":{"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":null,"sandbox":"workspace-write"}})).unwrap(),
                serde_json::from_value(serde_json::json!({"id":"ledger-chat","deviceId":"local","spaceId":"ledger","cwd":ledger_path,"title":"Ledger billing screens","archived":false,"createdAt":"2026-10-24T22:00:00Z","config":{"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":null,"sandbox":"workspace-write"}})).unwrap(),
            ];
            s
        });
        let boot = EngineBootConfig { data_dir: data.clone(), ipc_port: 0, edge_url: String::new(), edge_token: None, org_id: None, workos_client_id: None, default_harness: HarnessId::ClaudeCode };
        let window = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(12.), px(30.)), size(px(1280.), px(800.))))),
            titlebar: Some(gpui::TitlebarOptions { title: None, appears_transparent: true, traffic_light_position: Some(gpui::point(px(14.), px(14.))) }),
            app_owns_titlebar_drag: true,
            window_background: theme::Theme::of(cx).window_background_appearance(),
            ..Default::default()
        }, |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))).unwrap();
        appearance::reapply_window_background(cx);
        state.update(cx, |_, cx| cx.notify());
        cx.activate(true);
        let seen = Arc::new(Mutex::new(Seen::default()));
        cx.spawn(async move |cx| loop {
            pause(cx, 40).await;
            present(window, cx);
        })
        .detach();
        cx.spawn(async move |cx| {
            let run: anyhow::Result<()> = async {
                bring_to_front();
                pause(cx, 1000).await;
                state.update(cx, |s, cx| {
                    let entries = serde_json::from_value(serde_json::json!([
                        {"id":"fixture-user","role":"user","parts":[{"id":"text","kind":"text","text":"Design a calm landing page for Fieldnotes. Warm neutrals, a serif headline, and make the spacing tweakable."}],"createdAt":1792886400000_i64,"deviceId":"local"},
                        {"id":"fixture-assistant","role":"assistant","parts":[{"id":"text","kind":"text","text":"The first version is in `designs/landing.html`, open in the Design pane.\n\nIt uses the project’s green with an amber highlight, a New York headline and three feature cards. `--radius`, `--gap` and both colours are `@tweak` variables, so you can try values without asking me."}],"createdAt":1792886401000_i64,"deviceId":"local","status":"complete"}
                    ])).unwrap();
                    s.receive_transcript_frame(halterio_doc::TranscriptFrame::Reset { reset: entries }, cx).unwrap();
                });
                let theme = if light { "light" } else { "dark" };
                if std::env::var_os("HALTERIO_DESIGN_EMPTY").is_some() {
                    // A checkout without designs/: the empty state.
                    std::fs::remove_dir_all(checkout.join("designs"))?;
                    window.update(cx, |shell, window, cx| shell.fixture_open_design(checkout.clone(), None, None, window, cx))?;
                    pause(cx, 1000).await;
                    return capture(&output, &format!("design-empty-{theme}"), cx).await;
                }
                let view = window
                    .update(cx, |shell, window, cx| shell.fixture_open_design(checkout.clone(), Some("designs/landing.html"), None, window, cx))?
                    .ok_or_else(|| anyhow::anyhow!("no design view"))?;
                let sink = seen.clone();
                cx.update(|cx| {
                    cx.subscribe(&view, move |_, event, _| match event {
                        DesignEvent::Message(BridgeMessage::Loaded(loaded)) => {
                            eprintln!("loaded {} ({}×{}) “{}”", loaded.path, loaded.width, loaded.height, loaded.title);
                            sink.lock().unwrap().loads += 1;
                        }
                        DesignEvent::Message(BridgeMessage::Console(console)) => {
                            eprintln!("console.{:?}: {}", console.level, console.message);
                            sink.lock().unwrap().console.push(console.message.clone());
                        }
                        DesignEvent::Message(other) => eprintln!("message {other:?}"),
                        DesignEvent::Changed => {}
                        DesignEvent::OpenLink(url) => eprintln!("link {url}"),
                        DesignEvent::LinkTooLong => eprintln!("link too long"),
                    })
                    .detach();
                });
                let wait_loads = async |cx: &mut AsyncApp, n: usize, what: &str| -> anyhow::Result<()> {
                    for _ in 0..100 {
                        if seen.lock().unwrap().loads >= n {
                            return Ok(());
                        }
                        pause(cx, 100).await;
                    }
                    anyhow::bail!("timed out waiting for {what}")
                };
                wait_loads(cx, 1, "the first load").await?;
                pause(cx, 600).await;
                if std::env::var_os("HALTERIO_DESIGN_CANVAS_ONLY").is_some() {
                    return canvas_steps(window, state.clone(), &checkout, &ledger, &output, theme, cx).await;
                }
                anyhow::ensure!(
                    seen.lock().unwrap().console.iter().any(|m| m == "Landing design ready"),
                    "the page's console.info didn't reach the app"
                );
                capture(&output, &format!("design-fit-{theme}"), cx).await?;
                // The page's CSP: fetch reaches the design's own files, not
                // other origins; hidden files and files outside designs/ 404.
                view.read_with(cx, |view, _| view.fixture_eval(
                    "(() => { const s = document.createElement('script'); s.textContent = `\
                       const probe = (name, url) => fetch(url).then(r => console.log(name + ' ' + r.status), () => console.log(name + ' blocked'));\
                       probe('csp-self', 'assets/mark.svg');\
                       probe('csp-https', 'https://example.com/');\
                       probe('csp-dotfile', '/.env');\
                       probe('csp-outside', '/src/main.rs');`; document.documentElement.appendChild(s); })()"
                ));
                let mut probes = Vec::new();
                for _ in 0..50 {
                    probes = seen.lock().unwrap().console.iter().filter(|m| m.starts_with("csp-")).cloned().collect::<Vec<_>>();
                    if probes.len() == 4 {
                        break;
                    }
                    pause(cx, 100).await;
                }
                probes.sort();
                eprintln!("csp probes: {probes:?}");
                anyhow::ensure!(
                    probes == ["csp-dotfile 404", "csp-https blocked", "csp-outside 404", "csp-self 200"],
                    "unexpected fetch results under the CSP: {probes:?}"
                );

                // The view's own snapshots (the next step's design_screenshot).
                let shot = view.update(cx, |view, cx| view.snapshot(false, cx)).await.map_err(anyhow::Error::msg)?;
                std::fs::write(output.join("snapshot-viewport.png"), &shot.png)?;
                eprintln!("viewport snapshot {}×{}", shot.width, shot.height);
                let full = view.update(cx, |view, cx| view.snapshot(true, cx)).await.map_err(anyhow::Error::msg)?;
                std::fs::write(output.join("snapshot-full-page.png"), &full.png)?;
                eprintln!("full-page snapshot {}×{}", full.width, full.height);
                anyhow::ensure!(full.height > shot.height, "the full-page snapshot isn't taller than the viewport");
                pause(cx, 400).await;

                view.update(cx, |view, cx| view.set_viewport(Viewport::Mobile, cx));
                pause(cx, 700).await;
                capture(&output, &format!("design-mobile-{theme}"), cx).await?;

                view.update(cx, |view, cx| view.set_viewport(Viewport::Tablet, cx));
                pause(cx, 700).await;
                capture(&output, &format!("design-tablet-{theme}"), cx).await?;

                view.update(cx, |view, cx| view.set_viewport(Viewport::Desktop, cx));
                pause(cx, 700).await;
                capture(&output, &format!("design-desktop-{theme}"), cx).await?;
                let desktop = view.update(cx, |view, cx| view.snapshot(false, cx)).await.map_err(anyhow::Error::msg)?;
                std::fs::write(output.join("snapshot-desktop.png"), &desktop.png)?;
                window.update(cx, |shell, _, cx| shell.fixture_design_mode(DesignMode::Comment, cx))?;
                pause(cx, 700).await;
                capture(&output, &format!("design-desktop-comment-{theme}"), cx).await?;

                window.update(cx, |shell, _, cx| shell.fixture_open_design_picker(cx))?;
                pause(cx, 500).await;
                capture(&output, &format!("design-picker-{theme}"), cx).await?;
                window.update(cx, |shell, _, cx| { shell.fixture_close_design_picker(cx); shell.fixture_design_mode(DesignMode::Browse, cx) })?;

                // Live reload, keeping scroll: the agent edits a note.
                view.update(cx, |view, cx| view.set_viewport(Viewport::Fit, cx));
                pause(cx, 500).await;
                view.read_with(cx, |view, _| view.fixture_eval("window.scrollTo(0, 420)"));
                pause(cx, 500).await;
                capture(&output, &format!("design-scrolled-{theme}"), cx).await?;
                let file = checkout.join("designs/landing.html");
                let html = std::fs::read_to_string(&file)?.replace("Kickoff, Tuesday", "Kickoff, Wednesday");
                std::fs::write(&file, html)?;
                wait_loads(cx, 2, "the live reload").await?;
                pause(cx, 700).await;
                capture(&output, &format!("design-reloaded-{theme}"), cx).await?;

                // Comment mode: pick an element, write, stage on the composer.
                view.read_with(cx, |view, _| view.fixture_eval("window.scrollTo(0, 0)"));
                window.update(cx, |shell, _, cx| shell.fixture_design_mode(DesignMode::Comment, cx))?;
                pause(cx, 400).await;
                window.update(cx, |shell, _, cx| shell.fixture_design_pick(".features .card:nth-of-type(2) h3", cx))?;
                pause(cx, 600).await;
                anyhow::ensure!(window.update(cx, |shell, _, _| shell.fixture_design_comment_open())?, "the pick didn't open a comment box");
                window.update(cx, |shell, _, cx| shell.fixture_design_comment("Try “Decisions that stick” here, and give this card the amber accent.", false, cx))?;
                pause(cx, 500).await;
                capture(&output, &format!("design-comment-box-{theme}"), cx).await?;
                window.update(cx, |shell, _, cx| shell.fixture_design_comment("Try “Decisions that stick” here, and give this card the amber accent.", true, cx))?;
                pause(cx, 600).await;
                anyhow::ensure!(!window.update(cx, |shell, _, _| shell.fixture_design_comment_open())?, "the comment box stayed open");
                let staged = state.read_with(cx, |s, _| s.review_comments("design-fixture").to_vec());
                anyhow::ensure!(staged.len() == 1 && staged[0].is_design(), "no design comment was staged");
                eprintln!("folded prompt:\n{}", comments::with_comments("", &staged));
                capture(&output, &format!("design-comment-staged-{theme}"), cx).await?;
                window.update(cx, |shell, _, cx| shell.fixture_design_mode(DesignMode::Browse, cx))?;

                // Tweaks: the strip lists the design's @tweak variables.
                let wait_file = async |cx: &mut AsyncApp, what: &str, ok: &dyn Fn(&str) -> bool| -> anyhow::Result<String> {
                    for _ in 0..60 {
                        let text = std::fs::read_to_string(&file)?;
                        if ok(&text) {
                            return Ok(text);
                        }
                        pause(cx, 100).await;
                    }
                    anyhow::bail!("timed out waiting for {what}")
                };
                let mut tweaks = Vec::new();
                for _ in 0..50 {
                    tweaks = window.update(cx, |shell, _, _| shell.fixture_design_tweaks())?;
                    if !tweaks.is_empty() {
                        break;
                    }
                    pause(cx, 100).await;
                }
                eprintln!("tweaks: {tweaks:?}");
                anyhow::ensure!(
                    tweaks.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>() == ["--accent", "--highlight", "--radius", "--gap"],
                    "the strip doesn't list the design's tweaks: {tweaks:?}"
                );
                pause(cx, 300).await;
                capture(&output, &format!("design-tweaks-{theme}"), cx).await?;
                // Drag --radius all the way (saved on release), then --gap, live.
                window.update(cx, |shell, _, cx| shell.fixture_drag_tweak("--radius", 1.0, true, cx))?;
                wait_file(cx, "--radius to be saved", &|text| text.contains("--radius: 32px;")).await?;
                wait_loads(cx, 3, "the reload after saving --radius").await?;
                pause(cx, 500).await;
                window.update(cx, |shell, _, cx| shell.fixture_drag_tweak("--gap", 0.75, false, cx))?;
                pause(cx, 400).await;
                let live = window.update(cx, |shell, _, _| shell.fixture_design_tweaks())?;
                anyhow::ensure!(live.iter().any(|(n, v)| n == "--gap" && v == "52px"), "the drag didn't move --gap: {live:?}");
                anyhow::ensure!(std::fs::read_to_string(&file)?.contains("--gap: 24px;"), "--gap was saved before the slider was let go");
                capture(&output, &format!("design-tweaks-live-{theme}"), cx).await?;
                window.update(cx, |shell, _, cx| shell.fixture_drag_tweak("--gap", 0.75, true, cx))?;
                window.update(cx, |shell, _, cx| shell.fixture_pick_tweak_color("--highlight", "#dc2626", cx))?;
                let saved = wait_file(cx, "--gap and --highlight to be saved", &|text| {
                    text.contains("--gap: 52px;") && text.contains("--highlight: #dc2626;")
                })
                .await?;
                let root = saved.lines().skip_while(|l| !l.contains(":root {")).take(6).collect::<Vec<_>>().join("\n");
                eprintln!("saved :root:\n{root}");
                pause(cx, 1200).await;
                capture(&output, &format!("design-tweaks-saved-{theme}"), cx).await?;

                // Edit text: a unique text is written into the file…
                view.read_with(cx, |view, _| view.fixture_eval("window.scrollTo(0, 0)"));
                window.update(cx, |shell, _, cx| shell.fixture_design_mode(DesignMode::Edit, cx))?;
                window.update(cx, |shell, _, cx| shell.fixture_design_text_edit(".eyebrow", "Notes for people who build", "Notes for teams who ship", cx))?;
                let edited = wait_file(cx, "the text edit to be written", &|text| text.contains(r#"<div class="eyebrow">Notes for teams who ship</div>"#)).await?;
                anyhow::ensure!(!edited.contains("Notes for people who build"), "the old text is still in the file");
                eprintln!("text edit written: <div class=\"eyebrow\">Notes for teams who ship</div>");
                pause(cx, 1200).await;
                capture(&output, &format!("design-edit-saved-{theme}"), cx).await?;
                // …and one across markup (the h1's <em>) goes to the agent.
                window.update(cx, |shell, _, cx| shell.fixture_design_text_edit("header.hero h1", "Make room for good work.", "Make room for great work.", cx))?;
                pause(cx, 600).await;
                let staged = state.read_with(cx, |s, _| s.review_comments("design-fixture").to_vec());
                anyhow::ensure!(staged.len() == 2 && staged[1].body.contains("from \"Make room for good work.\" to \"Make room for great work.\""), "the edit wasn't staged as a comment: {staged:?}");
                anyhow::ensure!(std::fs::read_to_string(&file)?.contains("<h1>Make room for <em>good</em> work.</h1>"), "the h1 was rewritten");
                capture(&output, &format!("design-edit-comment-{theme}"), cx).await?;
                window.update(cx, |shell, _, cx| shell.fixture_design_mode(DesignMode::Browse, cx))?;

                // The overflow menu, exports and Implement this.
                window.update(cx, |shell, _, cx| shell.fixture_open_design_overflow(cx))?;
                pause(cx, 500).await;
                capture(&output, &format!("design-overflow-{theme}"), cx).await?;
                window.update(cx, |shell, _, cx| shell.fixture_close_design_overflow(cx))?;
                window.update(cx, |shell, _, cx| shell.fixture_export_design(false, cx))?;
                let png = checkout.join("designs/exports/landing.png");
                let pdf = checkout.join("designs/exports/landing.pdf");
                for _ in 0..80 {
                    if png.exists() {
                        break;
                    }
                    pause(cx, 100).await;
                }
                pause(cx, 200).await;
                capture(&output, &format!("design-exported-{theme}"), cx).await?;
                window.update(cx, |shell, _, cx| shell.fixture_export_design(true, cx))?;
                for _ in 0..80 {
                    if pdf.exists() {
                        break;
                    }
                    pause(cx, 100).await;
                }
                pause(cx, 200).await;
                let png_bytes = std::fs::read(&png)?;
                let pdf_bytes = std::fs::read(&pdf)?;
                anyhow::ensure!(png_bytes.starts_with(b"\x89PNG"), "the PNG export isn't a PNG");
                anyhow::ensure!(pdf_bytes.starts_with(b"%PDF"), "the PDF export isn't a PDF");
                let pages = halterio_ui::design::model::pdf_page_count(&pdf_bytes);
                anyhow::ensure!(pages == 1, "the PDF export has {pages} pages, not one as tall as the page");
                std::fs::write(output.join(format!("export-landing-{theme}.png")), &png_bytes)?;
                std::fs::write(output.join(format!("export-landing-{theme}.pdf")), &pdf_bytes)?;
                eprintln!("exports: png {} KiB, pdf {} KiB", png_bytes.len() / 1024, pdf_bytes.len() / 1024);
                window.update(cx, |shell, window, cx| shell.fixture_implement_design(window, cx))?;
                pause(cx, 500).await;
                let draft = window.update(cx, |shell, _, cx| shell.fixture_composer_text(cx))?;
                anyhow::ensure!(draft.starts_with("Implement the design in `designs/landing.html`"), "Implement this didn't fill the draft: {draft}");
                capture(&output, &format!("design-implement-{theme}"), cx).await?;

                // The /design-canvas command in the composer's menu, then typed out.
                window.update(cx, |shell, window, cx| shell.fixture_set_composer_text("/des", window, cx))?;
                pause(cx, 600).await;
                capture(&output, &format!("design-command-menu-{theme}"), cx).await?;
                window.update(cx, |shell, window, cx| shell.fixture_set_composer_text("/design-canvas a pricing page with three plans", window, cx))?;
                pause(cx, 400).await;
                capture(&output, &format!("design-command-{theme}"), cx).await?;
                window.update(cx, |shell, window, cx| shell.fixture_set_composer_text("", window, cx))?;

                // Agents' screenshots. Another chat, never shown: its pane
                // isn't on screen, and the user stays where they are.
                let request = async |cx: &mut AsyncApp, value: serde_json::Value| -> anyhow::Result<serde_json::Value> {
                    let task = window.update(cx, |shell, _, cx| shell.fixture_design_request(value, cx))?;
                    task.await.ok_or_else(|| anyhow::anyhow!("no response"))
                };
                let save = |name: &str, response: &serde_json::Value| -> anyhow::Result<()> {
                    anyhow::ensure!(response["ok"] == true, "{name}: {}", response["error"]);
                    let png = base64::engine::general_purpose::STANDARD.decode(response["base64"].as_str().unwrap_or_default())?;
                    std::fs::write(output.join(format!("{name}.png")), &png)?;
                    eprintln!("{name}: {}×{} ({} KiB)", response["width"], response["height"], png.len() / 1024);
                    Ok(())
                };
                // Shots are at the page's scale: CSS px × the window's.
                let scale = f64::from(window.update(cx, |_, window, _| window.scale_factor())?);
                let hidden = request(cx, serde_json::json!({"requestId":"r-hidden","chatId":"design-fixture-b","kind":"screenshot","path":"designs/landing.html","viewport":"mobile"})).await?;
                save("agent-hidden-mobile", &hidden)?;
                let mobile = (390.0 * scale).round() as u64;
                anyhow::ensure!(hidden["width"].as_u64() == Some(mobile), "a mobile shot is 390 CSS px at {scale}x ({mobile} px): {}", hidden["width"]);
                let full = request(cx, serde_json::json!({"requestId":"r-hidden-full","chatId":"design-fixture-b","kind":"screenshot","viewport":"desktop","fullPage":true})).await?;
                save("agent-hidden-desktop-full", &full)?;
                let desktop = (1440.0 * scale).min(2000.0).round() as u64;
                anyhow::ensure!(full["width"].as_u64() == Some(desktop), "a desktop shot is 1440 CSS px at {scale}x, capped at 2000 px ({desktop} px): {}", full["width"]);
                pause(cx, 300).await;
                capture(&output, &format!("design-after-hidden-requests-{theme}"), cx).await?;
                // The chat on screen: the live page, at the page's scale.
                let visible = request(cx, serde_json::json!({"requestId":"r-visible","chatId":"design-fixture","kind":"screenshot","viewport":"tablet"})).await?;
                save("agent-visible-tablet", &visible)?;
                // A chat with nothing open and no path.
                let none = request(cx, serde_json::json!({"requestId":"r-none","chatId":"design-fixture-c","kind":"screenshot"})).await?;
                eprintln!("no design: {none}");
                anyhow::ensure!(none["ok"] == false && none["error"].as_str().is_some_and(|e| e.contains("pass a path")), "expected the no-design error");
                // A design_open for the other chat: its pane remembers it.
                request(cx, serde_json::json!({"requestId":"r-open","chatId":"design-fixture-b","kind":"open","path":"designs/onboarding.html","viewport":"mobile"})).await.ok();
                pause(cx, 300).await;
                window.update(cx, |shell, _, cx| shell.fixture_open_chat("design-fixture-b", cx))?;
                pause(cx, 1200).await;
                let shown = window.update(cx, |shell, _, cx| shell.fixture_design_on_screen("design-fixture-b", cx))?;
                anyhow::ensure!(shown.as_deref() == Some("designs/onboarding.html"), "the other chat's pane didn't show its design: {shown:?}");
                capture(&output, &format!("design-other-chat-{theme}"), cx).await?;
                window.update(cx, |shell, _, cx| shell.fixture_open_chat("design-fixture", cx))?;
                pause(cx, 800).await;

                // In-page navigation: a link to another design moves the view
                // (and what it edits); one to a file that isn't a design turns
                // editing off, with a hint and the way back.
                let wait_page = async |cx: &mut AsyncApp, path: &str, off: Option<&str>| -> anyhow::Result<()> {
                    for _ in 0..60 {
                        let (now, now_off) = view.read_with(cx, |view, _| (view.path().map(str::to_owned), view.off_design().map(str::to_owned)));
                        if now.as_deref() == Some(path) && now_off.as_deref() == off {
                            return Ok(());
                        }
                        pause(cx, 100).await;
                    }
                    anyhow::bail!("the view didn't follow the page to {path} ({off:?})")
                };
                view.read_with(cx, |view, _| view.fixture_eval("location.href = 'pricing.html'"));
                wait_page(cx, "designs/pricing.html", None).await?;
                anyhow::ensure!(view.read_with(cx, |view, _| view.design_path() == Some("designs/pricing.html")), "edits don't follow the link");
                pause(cx, 800).await;
                capture(&output, &format!("design-followed-link-{theme}"), cx).await?;
                view.read_with(cx, |view, _| view.fixture_eval("location.href = 'assets/mark.svg'"));
                wait_page(cx, "designs/pricing.html", Some("designs/assets/mark.svg")).await?;
                anyhow::ensure!(view.read_with(cx, |view, _| view.design_path().is_none()), "an asset page is still editable");
                pause(cx, 600).await;
                capture(&output, &format!("design-off-design-{theme}"), cx).await?;
                // Back (the page's own history) is followed too.
                view.read_with(cx, |view, _| view.fixture_eval("history.back()"));
                wait_page(cx, "designs/pricing.html", None).await?;
                view.update(cx, |view, cx| view.open("designs/landing.html", None, cx));
                wait_page(cx, "designs/landing.html", None).await?;
                pause(cx, 600).await;
                canvas_steps(window, state.clone(), &checkout, &ledger, &output, theme, cx).await
            }
            .await;
            if let Err(error) = run {
                eprintln!("Design fixture failed: {error:#}");
                *result.lock().unwrap() = Some(error.to_string());
            }
            if std::env::var_os("HALTERIO_DESIGN_KEEP_OPEN").is_some() {
                return;
            }
            drop(state);
            let _ = window.update(cx, |_, window, _| window.remove_window());
            pause(cx, 100).await;
            if result.lock().unwrap().is_some() {
                std::process::exit(1);
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    if let Some(error) = failure.lock().unwrap().take() {
        anyhow::bail!(error);
    }
    Ok(())
}
