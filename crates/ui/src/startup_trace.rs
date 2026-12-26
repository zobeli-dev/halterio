//! `HALTERIO_STARTUP_TRACE=1` prints launch milestones to stderr as wall-clock
//! milliseconds, so a driver that noted its spawn time can split startup into
//! phases (`scripts/perf-bench.mjs`). Pair it with `ZED_MEASUREMENTS=1`, which
//! makes GPUI print each drawn frame's duration. Off by default.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var_os("HALTERIO_STARTUP_TRACE").is_some_and(|v| !v.is_empty() && v != "0")
    })
}

/// Record `event` (one word) with the current wall-clock time.
pub fn mark(event: &str) {
    if !enabled() {
        return;
    }
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    eprintln!("halterio-startup {event} {:.3}", at.as_secs_f64() * 1000.0);
}

/// [`mark`], but only the first time `once` is passed.
pub fn mark_once(once: &AtomicBool, event: &str) {
    if enabled() && !once.swap(true, Ordering::Relaxed) {
        mark(event);
    }
}
