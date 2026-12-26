//! The pill at the notch, drawn offscreen to PNGs (works with the screen
//! locked): growing out of the notch, then the wings over one beat.
//!
//! `cargo run -p halterio-tray --example notch-fixture --features notch-fixture -- <dir> [working|needs] [flat]`
//!
//! `needs` shows a session waiting on you (amber wings); `flat` draws it for
//! a screen without a notch (24 pt menu bar) instead of this Mac's screen.

fn main() {
    #[cfg(target_os = "macos")]
    {
        let mut args = std::env::args().skip(1);
        let dir = std::path::PathBuf::from(args.next().unwrap_or_else(|| "notch-fixture".into()));
        let rest: Vec<String> = args.collect();
        let needs = rest.iter().any(|arg| arg == "needs");
        let flat = rest.iter().any(|arg| arg == "flat");
        let activity = halterio_tray::TrayActivity {
            working: 2,
            needs_you: u32::from(needs),
            open: None,
            notch: true,
        };
        let screen = flat.then_some((0.0, 24.0));
        match halterio_tray::capture_notch_fixture(activity, screen, &dir) {
            Ok(paths) => {
                for path in paths {
                    println!("{}", path.display());
                }
            }
            Err(err) => {
                eprintln!("couldn't write the frames: {err}");
                std::process::exit(1);
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    eprintln!("the notch pill is macOS-only");
}
