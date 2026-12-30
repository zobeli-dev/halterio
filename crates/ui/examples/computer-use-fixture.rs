//! Settings → Computer Use, isolated: the switch on with a synthetic frame in
//! the viewport. HALTERIO_COMPUTER_USE_OFF shows the switch off;
//! HALTERIO_PALETTE_LIGHT the light appearance; on macOS
//! HALTERIO_COMPUTER_USE_NO_AX shows Accessibility not yet allowed;
//! HALTERIO_COMPUTER_USE_PERSONAL turns on Clipboard and notifications, which
//! shows Copied passwords on macOS; HALTERIO_COMPUTER_USE_HIDDEN turns on the
//! hidden desktop on Windows.
//! `--capture <dir>` saves `settings.png` there and quits. Nothing is captured
//! or sent.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_engine::computer_use::{
    ComputerUseView, FrameKind, Permission, PermissionKind, ViewFrame,
};
use halterio_ui::*;

/// A stand-in desktop: a window with a title bar over a wallpaper gradient,
/// and a taskbar.
fn desktop_png(width: u32, height: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let in_window = (180..1020).contains(&x) && (90..560).contains(&y);
            let pixel = if y >= height - 40 {
                [32, 36, 44]
            } else if in_window && y < 122 {
                [235, 237, 241]
            } else if in_window {
                [250, 250, 252]
            } else {
                [
                    (40 + x * 60 / width) as u8,
                    (70 + y * 50 / height) as u8,
                    (130 + x * 40 / width) as u8,
                ]
            };
            rgba.extend([pixel[0], pixel[1], pixel[2], 255]);
        }
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .and_then(|mut w| w.write_image_data(&rgba))
            .unwrap();
    }
    out
}

fn main() -> anyhow::Result<()> {
    use base64::Engine as _;
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let enabled = std::env::var_os("HALTERIO_COMPUTER_USE_OFF").is_none();
    let view = ComputerUseView {
        supported: true,
        enabled,
        owner: enabled.then(|| "Fix the export dialog".into()),
        busy: false,
        app: None,
        personal_data: std::env::var_os("HALTERIO_COMPUTER_USE_PERSONAL").is_some(),
        clipboard_secrets: false,
        hidden_desktop: cfg!(windows)
            .then(|| std::env::var_os("HALTERIO_COMPUTER_USE_HIDDEN").is_some()),
        last_action: enabled.then(|| "click at (612, 104)".into()),
        last_note: enabled.then(|| {
            "The screen changed after this action. A change shows something happened; it does \
             not prove this action caused it, so check that it is the result you expected."
                .into()
        }),
        frame: enabled.then(|| ViewFrame {
            id: 7,
            kind: FrameKind::Screen,
            width: 1280,
            height: 720,
            png: base64::engine::general_purpose::STANDARD.encode(desktop_png(1280, 720)),
        }),
        // macOS: HALTERIO_COMPUTER_USE_NO_AX shows a missing permission.
        permissions: if cfg!(target_os = "macos") {
            vec![
                Permission {
                    kind: PermissionKind::ScreenRecording,
                    granted: true,
                },
                Permission {
                    kind: PermissionKind::Accessibility,
                    granted: std::env::var_os("HALTERIO_COMPUTER_USE_NO_AX").is_none(),
                },
            ]
        } else {
            Vec::new()
        },
    };
    let capture = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let settings = settings::UiSettings::default();
            settings::init(settings.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                settings.ui_font_family.clone(),
                settings.ui_font_size,
                settings.terminal_font_family.clone(),
                settings.terminal_font_size,
                settings.code_font_family.clone(),
                settings.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data.clone(), cx);
            appearance::init(
                if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                    appearance::AppearanceMode::Light
                } else {
                    appearance::AppearanceMode::Dark
                },
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            let state = cx.new(|_| state::AppState::new());
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(780.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        cx.new(|cx| {
                            settings::computer_use::ComputerUsePage::detached(state, Some(view), cx)
                        })
                    },
                )
                .expect("open the Computer Use fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(dir.join("settings.png")).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}
