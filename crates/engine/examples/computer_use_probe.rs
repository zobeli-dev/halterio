//! Exercise Computer Use capture on this machine without sending any input:
//! turn it on, take a screenshot, zoom into a region, write both PNGs.
//!
//! `cargo run -p halterio-engine --example computer_use_probe -- <out-dir> [x y w h]`

use base64::Engine as _;
use halterio_engine::computer_use::{self, ActionRequest};

fn save(dir: &std::path::Path, name: &str, seen: &computer_use::Observation) -> anyhow::Result<()> {
    let json = seen.to_json();
    let png = base64::engine::general_purpose::STANDARD
        .decode(json["image"]["data"].as_str().unwrap_or_default())?;
    std::fs::write(dir.join(format!("{name}.png")), png)?;
    println!("{name}: {}", serde_json::to_string(&json["frame"])?);
    println!("  {}", seen.note);
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().unwrap_or_else(|| "target/computer-use".into()));
    let zoom: Vec<f64> = args.filter_map(|a| a.parse().ok()).collect();
    std::fs::create_dir_all(&dir)?;
    let service = computer_use::service();
    service.set_enabled(true)?;
    let started = std::time::Instant::now();
    let screen = service.screenshot("probe")?;
    println!("screenshot took {:?}", started.elapsed());
    save(&dir, "screen", &screen)?;
    let [x, y, width, height] = zoom[..] else {
        return Ok(());
    };
    let request: ActionRequest = serde_json::from_value(serde_json::json!({
        "action": "zoom", "x": x, "y": y, "width": width, "height": height,
    }))?;
    let zoomed = service.act("probe", request, Some(screen.frame.id))?;
    save(&dir, "zoom", &zoomed)?;
    service.set_enabled(false)?;
    Ok(())
}
