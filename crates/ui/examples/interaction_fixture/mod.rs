//! Shared viewport controls for the native question, retry and composer fixtures.
use gpui::{AnyWindowHandle, App, Pixels, Size, px, size};
use halterio_ui::{settings::UiSettings, typography::UiFontSize};

pub fn settings() -> UiSettings {
    let mut settings = UiSettings::default();
    if std::env::var_os("HALTERIO_FIXTURE_LARGE").is_some() {
        settings.ui_font_size = *UiFontSize::ALL.last().unwrap();
    }
    settings
}

pub fn viewport(width: f32, height: f32) -> Size<Pixels> {
    let (width, height) = std::env::var("HALTERIO_FIXTURE_SIZE")
        .ok()
        .and_then(|value| {
            let (w, h) = value.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((width, height));
    size(px(width), px(height))
}

/// Save one frame after the fixture's initial content has appeared.
pub fn capture(window: AnyWindowHandle, name: &str, wait_ms: u64, cx: &mut App) {
    let Some(dir) = std::env::args().skip_while(|arg| arg != "--capture").nth(1) else {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        return;
    };
    let path = std::path::PathBuf::from(&dir).join(format!("{name}.png"));
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(wait_ms))
            .await;
        std::fs::create_dir_all(dir).expect("create capture directory");
        window
            .update(cx, |_, w, cx| {
                w.draw(cx).clear();
                w.render_to_image()
                    .expect("capture native fixture")
                    .save(path)
                    .expect("save fixture image");
                // Release the composer's input and focus handle before quitting.
                w.remove_window();
            })
            .expect("capture fixture window");
        cx.update(|cx| cx.quit());
    })
    .detach();
}
