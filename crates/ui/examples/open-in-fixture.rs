//! The session card's "Open in" control, closed and open, on the first frame.
//!
//! The process's PATH and XDG data dir point at a temp install of VS Code,
//! Zed, a terminal, and Files, each with its own icon file. Rendering goes
//! through `external_apps::app_icon`, which resolves those icons before the
//! row is built. Pass a directory; the fixture writes
//! `open-in-closed.png` and `open-in-open.png` there.
//!
//! Labels follow this host: Linux says "Files", Windows "File Explorer",
//! macOS "Finder".
//!
//! `HALTERIO_OPEN_IN_REMOTE` draws the card for a checkout on another
//! computer instead (T13): "Open in VS Code over SSH" with its editor list
//! for a computer with an SSH host, and "Set up SSH…" beside it for one
//! without. The files are then `open-in-remote-closed.png` and
//! `open-in-remote-open.png`.
//! `HALTERIO_OPEN_IN_EXPANDED` starts with the list open, for an outside
//! screen grab.

use std::path::{Path, PathBuf};

use gpui::{
    AppContext, Bounds, Context, IntoElement, ParentElement, Render, WindowBounds, WindowOptions,
    div, prelude::*, px, size,
};
use halterio_ui::*;
use image::GenericImageView;

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    let output = PathBuf::from(std::env::args().nth(1).expect("output directory"));
    std::fs::create_dir_all(&output)?;
    let report_path = output.join("result.txt");
    let remote = std::env::var_os("HALTERIO_OPEN_IN_REMOTE").is_some();
    let (closed_png, open_png) = if remote {
        ("open-in-remote-closed.png", "open-in-remote-open.png")
    } else {
        ("open-in-closed.png", "open-in-open.png")
    };
    let install = tempfile::tempdir()?;
    install_fixture_apps(install.path())?;

    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let prefs = settings::UiSettings::default();
            settings::init(prefs.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                prefs.ui_font_family.clone(),
                prefs.ui_font_size,
                prefs.terminal_font_family.clone(),
                prefs.terminal_font_size,
                prefs.code_font_family.clone(),
                prefs.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data, cx);
            appearance::init(
                appearance::AppearanceMode::Dark,
                prefs.theme_selection,
                prefs.accent,
                prefs.surface,
                cx,
            );

            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.0), px(40.0)),
                            size(px(if remote { 640.0 } else { 420.0 }), px(560.0)),
                        ))),
                        titlebar: Some(gpui::TitlebarOptions {
                            title: Some("Halterio Open In".into()),
                            appears_transparent: false,
                            traffic_light_position: None,
                        }),
                        show: true,
                        focus: true,
                        ..Default::default()
                    },
                    |_window, cx| {
                        cx.new(|_| Fixture {
                            // A grab from outside never answers the wait for
                            // the closed png: start open to see the list.
                            expanded: std::env::var_os("HALTERIO_OPEN_IN_EXPANDED").is_some(),
                            remote,
                        })
                    },
                )
                .unwrap();
            cx.activate(true);
            cx.spawn(async move |cx| {
                let result: anyhow::Result<()> = async {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(400))
                        .await;
                    capture_or_external(window, cx, &output, closed_png).await?;
                    assert_color(
                        &output.join(closed_png),
                        [0, 122, 204],
                        "closed trigger",
                    )?;
                    window.update(cx, |fixture, _, cx| {
                        fixture.expanded = true;
                        cx.notify();
                    })?;
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(250))
                        .await;
                    capture_or_external(window, cx, &output, open_png).await?;
                    let expected: &[([u8; 3], &str)] = if remote {
                        // Editors only: Terminal and Files stay local.
                        &[([0, 122, 204], "VS Code"), ([255, 145, 0], "Zed")]
                    } else {
                        &[
                            ([0, 122, 204], "VS Code"),
                            ([255, 145, 0], "Zed"),
                            ([32, 180, 96], "Terminal"),
                            ([240, 190, 48], "Files"),
                        ]
                    };
                    for (color, name) in expected {
                        assert_color(&output.join(open_png), *color, name)?;
                    }
                    std::fs::write(
                        output.join("result.txt"),
                        "PASS: open-in icons are in the first closed frame and in the open list.\n",
                    )?;
                    Ok(())
                }
                .await;
                if let Err(error) = result {
                    eprintln!("open-in fixture failed: {error:#}");
                    let _ = std::fs::write(output.join("result.txt"), format!("FAIL: {error:#}\n"));
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    let report = std::fs::read_to_string(&report_path).unwrap_or_default();
    anyhow::ensure!(report.starts_with("PASS"), "{report}");
    Ok(())
}

struct Fixture {
    expanded: bool,
    remote: bool,
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        let popup = theme.for_popup();
        let app = external_apps::preferred_app(Some("vscode"));
        let expanded = self.expanded;
        let root = div()
            .size_full()
            .bg(theme.bg)
            .flex()
            .items_center()
            .justify_center()
            .gap(px(24.0))
            .font_family(theme.font_sans.clone())
            .text_color(theme.text);
        if self.remote {
            return root
                .items_start()
                .pt(px(40.0))
                .child(remote_card(&popup, Some("me@studio"), expanded))
                .child(remote_card(&popup, None, false));
        }
        root.child(card(&popup, app, expanded, cx))
    }
}

fn card(
    theme: &theme::Theme,
    app: external_apps::OpenApp,
    expanded: bool,
    cx: &mut Context<Fixture>,
) -> gpui::Div {
    let mut body = div()
        .w(px(272.0))
        .flex()
        .flex_col()
        .rounded(px(popover::CARD_RADIUS))
        .overflow_hidden()
        .border_1()
        .border_color(theme.border)
        .bg(popover::surface_bg(theme))
        .p(px(popover::CARD_INSET))
        .gap(px(popover::MENU_GAP))
        .child(info_row(
            theme,
            icons::icon(icons::LAPTOP)
                .size(px(15.0))
                .text_color(theme.text_muted)
                .into_any_element(),
            "LAP-DASC1",
        ))
        .child(open_in_row(theme, app, expanded, cx));
    if expanded {
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p(px(4.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme::ink(0.03));
        for choice in external_apps::apps_for(external_apps::OpenTarget::Folder) {
            list = list.child(external_apps::app_row(
                theme,
                format!("open-in-{}", choice.key()),
                choice,
                choice.label(),
                choice == app,
            ));
        }
        body = body.child(list);
    }
    body.child(info_row(
        theme,
        icons::icon(icons::FOLDER)
            .size(px(15.0))
            .text_color(gpui::rgb(0x3dd68c))
            .into_any_element(),
        "portal-meta",
    ))
    .child(
        info_row(
            theme,
            icons::icon(icons::GIT_BRANCH)
                .size(px(15.0))
                .text_color(theme.text_muted)
                .into_any_element(),
            "main",
        )
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .text_size(px(11.0))
                .font_family(theme.font_mono.clone())
                .child(div().text_color(gpui::rgb(0x3dd68c)).child("+127"))
                .child(div().text_color(gpui::rgb(0xf07178)).child("−0")),
        ),
    )
    .child(popover::picker_divider())
    .child(popover::menu_heading(theme, "Actions"))
    .child(info_row(
        theme,
        icons::icon(icons::PLUS)
            .size(px(15.0))
            .text_color(theme.text_muted)
            .into_any_element(),
        "Add action",
    ))
}

/// The card for a session on another computer, through the same row
/// builders the Shell uses (`ssh_remote`).
fn remote_card(theme: &theme::Theme, host: Option<&str>, expanded: bool) -> gpui::Div {
    let path = "/home/me/portal-meta";
    div()
        .w(px(272.0))
        .flex()
        .flex_col()
        .rounded(px(popover::CARD_RADIUS))
        .overflow_hidden()
        .border_1()
        .border_color(theme.border)
        .bg(popover::surface_bg(theme))
        .p(px(popover::CARD_INSET))
        .gap(px(popover::MENU_GAP))
        .child(info_row(
            theme,
            icons::icon(icons::MONITOR)
                .size(px(15.0))
                .text_color(theme.text_muted)
                .into_any_element(),
            if host.is_some() { "Studio" } else { "Mac mini" },
        ))
        .children(ssh_remote::fixture_rows(theme, host, path, expanded))
        .child(info_row(
            theme,
            icons::icon(icons::FOLDER)
                .size(px(15.0))
                .text_color(gpui::rgb(0x3dd68c))
                .into_any_element(),
            "portal-meta",
        ))
        .child(info_row(
            theme,
            icons::icon(icons::GIT_BRANCH)
                .size(px(15.0))
                .text_color(theme.text_muted)
                .into_any_element(),
            "main",
        ))
}

fn open_in_row(
    theme: &theme::Theme,
    app: external_apps::OpenApp,
    expanded: bool,
    cx: &mut Context<Fixture>,
) -> gpui::Stateful<gpui::Div> {
    popover::picker_row(theme, false, false, "session-info-open-in")
        .id("session-info-open-in")
        .child(popover::picker_icon_slot(external_apps::app_icon(
            app, 15.0, theme,
        )))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(format!("Open in {}", app.label())),
        )
        .child(
            div()
                .id("session-info-open-in-more")
                .size(px(22.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.expanded = !this.expanded;
                    cx.notify();
                }))
                .child(
                    icons::icon(if expanded {
                        icons::ALT_ARROW_UP
                    } else {
                        icons::ALT_ARROW_DOWN
                    })
                    .size(px(14.0))
                    .text_color(theme.text_muted),
                ),
        )
}

fn info_row(theme: &theme::Theme, glyph: gpui::AnyElement, label: &str) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .min_h(px(popover::PICKER_ROW_HEIGHT))
        .px(px(9.0))
        .text_size(typography::ui_rems(13.0))
        .text_color(theme.text)
        .child(popover::picker_icon_slot(glyph))
        .child(div().flex_1().min_w_0().truncate().child(label.to_string()))
}

fn capture(
    window: gpui::WindowHandle<Fixture>,
    cx: &mut gpui::AsyncApp,
    output: &Path,
    name: &str,
) -> anyhow::Result<()> {
    // Draw from the window, not from inside the root view's update. Updating
    // the view leases it, and the draw that follows would try to lease it
    // again.
    cx.update_window(window.into(), |_, window, cx| {
        window.draw(cx).clear();
        window.render_to_image()?.save(output.join(name))?;
        anyhow::Ok(())
    })?
}

/// `render_to_image` exists on the test platform. A real Linux window does
/// not implement it, so the fixture writes `ready-<name>` and waits for an
/// outside capturer to put the png in place.
async fn capture_or_external(
    window: gpui::WindowHandle<Fixture>,
    cx: &mut gpui::AsyncApp,
    output: &Path,
    name: &str,
) -> anyhow::Result<()> {
    if capture(window, cx, output, name).is_ok() {
        return Ok(());
    }
    std::fs::write(output.join(format!("ready-{name}")), "1")?;
    let png = output.join(name);
    for _ in 0..200 {
        if png.is_file() {
            return Ok(());
        }
        cx.background_executor()
            .timer(std::time::Duration::from_millis(50))
            .await;
    }
    anyhow::bail!("no screenshot for {name}")
}

fn assert_color(path: &Path, color: [u8; 3], what: &str) -> anyhow::Result<()> {
    let image = image::open(path)?;
    let found = image.pixels().any(|pixel| {
        let [r, g, b, a] = pixel.2.0;
        a > 200
            && (r as i16 - color[0] as i16).abs() < 48
            && (g as i16 - color[1] as i16).abs() < 48
            && (b as i16 - color[2] as i16).abs() < 48
    });
    anyhow::ensure!(
        found,
        "{what} icon color {color:?} is missing from {}",
        path.display()
    );
    Ok(())
}

fn install_fixture_apps(root: &Path) -> anyhow::Result<()> {
    let bin = root.join("bin");
    let share = root.join("share");
    std::fs::create_dir_all(&bin)?;
    let icons = share.join("icons/hicolor/48x48/apps");
    let apps = share.join("applications");
    std::fs::create_dir_all(&icons)?;
    std::fs::create_dir_all(&apps)?;

    write_program(&bin, "code", [0, 122, 204, 255])?;
    write_program(&bin, "zed", [255, 145, 0, 255])?;
    write_program(&bin, "x-terminal-emulator", [32, 180, 96, 255])?;

    let files = icons.join("org.gnome.Nautilus.png");
    std::fs::write(&files, tile([240, 190, 48, 255]))?;
    std::fs::write(
        apps.join("org.gnome.Nautilus.desktop"),
        "[Desktop Entry]\nName=Files\nIcon=org.gnome.Nautilus\n",
    )?;

    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut joined = bin.into_os_string();
    joined.push(":");
    joined.push(path);
    // SAFETY: the fixture process owns these variables and sets them before
    // any app lookup. Nothing else in this process reads them concurrently.
    unsafe {
        std::env::set_var("PATH", joined);
        std::env::set_var("XDG_DATA_HOME", &share);
    }
    Ok(())
}

fn write_program(bin: &Path, name: &str, color: [u8; 4]) -> anyhow::Result<()> {
    std::fs::write(bin.join(name), format!("#!/bin/sh\n# {name}\n"))?;
    std::fs::write(bin.join(format!("{name}.png")), tile(color))?;
    Ok(())
}

fn tile(color: [u8; 4]) -> Vec<u8> {
    let mut image = image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 0]));
    for y in 0..64 {
        for x in 0..64 {
            let dx = x as i32 - 32;
            let dy = y as i32 - 32;
            if dx * dx + dy * dy <= 28 * 28 {
                image.put_pixel(x, y, image::Rgba(color));
            }
        }
    }
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("png");
    bytes
}
