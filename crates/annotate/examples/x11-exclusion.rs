//! Checks on a live X11 display that Annotate's screenshots leave its own
//! windows out: opens a red override-redirect window shaped like a stroke
//! of ink, captures the display under the pointer with and without leaving
//! it out, and counts the red pixels in each.
//!
//! `cargo run -p halterio-annotate --example x11-exclusion -- <out dir>`
#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
    use x11rb::protocol::xproto::{
        ClipOrdering, ConnectionExt as _, CreateWindowAux, Rectangle, WindowClass,
    };

    use halterio_annotate::platform::{self, ScreenSource};

    let out = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&out)?;
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].clone();
    let window = conn.generate_id()?;
    conn.create_window(
        root.root_depth,
        window,
        root.root,
        200,
        200,
        600,
        400,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new()
            .background_pixel(0x00ff_0000)
            .override_redirect(1),
    )?;
    // A diagonal "stroke": a staircase of small rectangles.
    let stroke: Vec<Rectangle> = (0..40)
        .map(|i| Rectangle {
            x: i * 14,
            y: i * 9,
            width: 24,
            height: 16,
        })
        .collect();
    conn.shape_rectangles(
        SO::SET,
        SK::BOUNDING,
        ClipOrdering::UNSORTED,
        window,
        0,
        0,
        &stroke,
    )?;
    conn.map_window(window)?;
    conn.flush()?;
    std::thread::sleep(std::time::Duration::from_millis(500));

    let display = platform::display_at(platform::input().pointer).expect("a display");
    println!("display {display:?}, scale {}", platform::x11_scale());
    let mut source = ScreenSource::new(display);
    let with = source.capture(&[], 4096)?;
    let without = source.capture(&[window], 4096)?;
    let red = |image: &platform::Image| {
        image
            .rgba
            .chunks_exact(4)
            .filter(|p| p[0] > 240 && p[1] < 20 && p[2] < 20)
            .count()
    };
    halterio_annotate::render::write_png(&out.join("with-window.png"), &with)?;
    halterio_annotate::render::write_png(&out.join("without-window.png"), &without)?;
    println!(
        "red pixels: {} with the window, {} with it left out",
        red(&with),
        red(&without)
    );
    conn.destroy_window(window)?;
    conn.flush()?;
    anyhow::ensure!(red(&with) > 1000, "the window didn't show in the capture");
    anyhow::ensure!(red(&without) == 0, "the window showed though left out");
    println!("ok");
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("X11 only");
}
