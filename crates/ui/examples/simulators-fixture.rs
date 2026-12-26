//! The side pane's Simulators surface, isolated. HALTERIO_SIMULATORS picks
//! the state: `hub` (setup, step 1, hub off), `installing`, `platforms`
//! (step 2), `agents` (step 3), `list` (the default), `viewer` (an open
//! simulator with a synthetic screen), `off` (hub turned off after setup)
//! or `failed`. HALTERIO_PALETTE_LIGHT shows the light appearance.
//! `--capture <dir>` saves `<state>.png` there and quits. Nothing is
//! installed, started or streamed.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_engine::simulators::{
    HubStatus, PlatformSupport, Simulator, SimulatorPlatform, SimulatorSettings, SimulatorsView,
};
use halterio_ui::*;

fn simulator(id: &str, name: &str, platform: SimulatorPlatform, booted: bool) -> Simulator {
    Simulator {
        id: id.into(),
        name: name.into(),
        platform,
        version: match platform {
            SimulatorPlatform::Ios => "iOS 18.5".into(),
            SimulatorPlatform::Android => "Android 15".into(),
        },
        booted,
        physical: false,
    }
}

/// A stand-in home screen: wallpaper, a status bar, a grid of app icons
/// and a dock.
fn phone_screen(width: u32, height: u32) -> image::RgbaImage {
    image::RgbaImage::from_fn(width, height, |x, y| {
        let (fx, fy) = (x as f32 / width as f32, y as f32 / height as f32);
        let cell_x = (fx * 4.0).fract();
        let row = (fy - 0.08) * 9.0;
        let in_grid =
            (0.08..0.62).contains(&fy) && (0.18..0.82).contains(&cell_x) && row.fract() < 0.62;
        let in_dock = (0.86..0.95).contains(&fy) && (0.05..0.95).contains(&fx);
        let pixel = if fy < 0.035 {
            [20, 20, 28]
        } else if in_grid {
            let hue = ((fx * 4.0).floor() + row.floor() * 4.0) as u32;
            [
                (90 + hue * 37 % 160) as u8,
                (120 + hue * 53 % 120) as u8,
                (200 - hue * 29 % 120) as u8,
            ]
        } else if in_dock {
            [235, 236, 242]
        } else {
            [
                (40.0 + 80.0 * fy) as u8,
                (60.0 + 40.0 * fx) as u8,
                (120.0 + 90.0 * (1.0 - fy)) as u8,
            ]
        };
        image::Rgba([pixel[0], pixel[1], pixel[2], 255])
    })
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let state_name = std::env::var("HALTERIO_SIMULATORS").unwrap_or_else(|_| "list".into());
    let simulators = vec![
        simulator("A1", "iPhone 16 Pro", SimulatorPlatform::Ios, true),
        simulator("A2", "iPhone 16", SimulatorPlatform::Ios, false),
        simulator("A3", "iPad Air 11-inch (M3)", SimulatorPlatform::Ios, false),
        simulator("Pixel_9", "Pixel_9", SimulatorPlatform::Android, false),
    ];
    let platforms = vec![
        PlatformSupport {
            platform: SimulatorPlatform::Ios,
            available: true,
            reason: None,
        },
        PlatformSupport {
            platform: SimulatorPlatform::Android,
            available: !matches!(state_name.as_str(), "platforms"),
            reason: Some(
                "Android SDK Command-line Tools (latest) are missing from \
                 /Users/you/Library/Android/sdk. Install them in Android Studio's SDK Manager."
                    .into(),
            ),
        },
    ];
    let onboarded = !matches!(
        state_name.as_str(),
        "hub" | "installing" | "platforms" | "agents"
    );
    let enabled = !matches!(state_name.as_str(), "hub" | "off");
    let hub = match state_name.as_str() {
        "hub" | "off" => HubStatus::Stopped,
        "installing" => HubStatus::Installing,
        "failed" => HubStatus::Failed,
        _ => HubStatus::Ready,
    };
    let view = SimulatorsView {
        settings: SimulatorSettings {
            enabled,
            agent_access: state_name == "agents",
            onboarding_completed: onboarded,
        },
        platforms,
        hub,
        hub_installed: state_name != "hub",
        hub_version: "0.15.3".into(),
        detail: match state_name.as_str() {
            "installing" => Some("Installing device hub 0.15.3…".into()),
            "failed" => Some(
                "The device hub installs with npm, which was not found. Install Node.js (it \
                 includes npm), then try again."
                    .into(),
            ),
            _ => None,
        },
        simulators: if state_name == "platforms" {
            simulators
                .into_iter()
                .filter(|s| s.platform == SimulatorPlatform::Ios)
                .collect()
        } else {
            simulators
        },
        listed: hub == HubStatus::Ready,
        ..SimulatorsView::default()
    };
    let step = match state_name.as_str() {
        "hub" | "installing" => Some(0),
        "platforms" => Some(1),
        "agents" => Some(2),
        _ => None,
    };
    let frame = (state_name == "viewer").then(|| {
        (
            simulator("A1", "iPhone 16 Pro", SimulatorPlatform::Ios, true),
            phone_screen(603, 1311),
        )
    });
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
            let window = cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(420.), px(760.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| simulators::SimulatorsPanel::detached(view, step, frame, cx)),
            )
            .expect("open the Simulators fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let name = state_name.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(dir.join(format!("{name}.png"))).ok();
                        }
                    });
                    let _ = cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}
