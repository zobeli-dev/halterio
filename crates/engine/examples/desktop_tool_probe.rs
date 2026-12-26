//! Run the `desktop` tool through the engine's rules, with the real CLI:
//! `HALTERIO_AGENT_DESKTOP=<cli> cargo run -p halterio-engine --example desktop_tool_probe -- '<json>' ...`
//! Each argument is one request. Prints each result's first characters and
//! turns Computer Use off afterwards, which deletes the CLI's stored snapshots.
//!
//! `@last` in a request stands for the first ref in the previous result, and
//! `PROBE_PERSONAL=1` turns on the clipboard and notifications switch.
//!
//! With `PROBE_PREVIEW=<path>`, waits a moment after each request, reports what
//! the side pane would show, and writes the latest image there.

use std::time::Duration;

use base64::Engine as _;
use halterio_engine::computer_use;

fn main() -> anyhow::Result<()> {
    let service = computer_use::service();
    service.set_enabled(true)?;
    if std::env::var_os("PROBE_PERSONAL").is_some() {
        service.set_personal_data(true)?;
    }
    let mut last_ref = String::new();
    for raw in std::env::args().skip(1) {
        let raw = raw.replace("@last", &last_ref);
        let request: serde_json::Value = serde_json::from_str(&raw)?;
        print!("{raw}\n  -> ");
        match service.desktop_tool("probe", request) {
            Ok(seen) => {
                if let Some(at) = seen.tree.find("\"ref_id\":\"") {
                    let rest = &seen.tree[at + 10..];
                    last_ref = rest[..rest.find('"').unwrap_or(0)].to_string();
                }
                let text: String = seen.tree.chars().take(240).collect();
                println!("[{}] {text}", seen.app);
            }
            Err(error) => println!("REFUSED: {error}"),
        }
        if let Some(path) = std::env::var_os("PROBE_PREVIEW") {
            std::thread::sleep(Duration::from_millis(1500));
            let view = service.view();
            match &view.frame {
                Some(frame) => {
                    let png = base64::engine::general_purpose::STANDARD.decode(&frame.png)?;
                    println!(
                        "  pane: {:?}, {}x{}, {} KB, frame {}",
                        view.app,
                        frame.width,
                        frame.height,
                        png.len() / 1024,
                        frame.id
                    );
                    std::fs::write(&path, png)?;
                }
                None => println!("  pane: {:?}, no image", view.app),
            }
        }
    }
    service.set_enabled(false)?;
    Ok(())
}
