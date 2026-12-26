//! `halterio-menubar` — the background engine's macOS menu bar icon, as a
//! process of its own: the engine starts it and drives it over stdin/stdout
//! (`halterio_tray::menubar`). It ships in `Halterio.app/Contents/Helpers`
//! with an embedded Info.plist (`dist/macos/Info-menubar.plist`).

#[cfg(target_os = "macos")]
fn main() {
    halterio_tray::menubar::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("halterio-menubar is macOS-only; the engine shows the tray icon itself elsewhere");
    std::process::exit(2);
}
