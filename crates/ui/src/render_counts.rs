//! How many times the big views have rendered on this thread, for benchmarks
//! (`examples/frame-bench.rs`). The root shell renders once per drawn frame,
//! so its count is the frame count; the sidebar and transcript counts show how
//! often a frame rebuilt them instead of reusing their cached scene, and
//! `shell-notify` how often the shell was notified (which rebuilds both).

use std::cell::Cell;

thread_local! {
    static COUNTS: [Cell<u64>; 4] = const { [Cell::new(0), Cell::new(0), Cell::new(0), Cell::new(0)] };
}

fn slot(view: &str) -> Option<usize> {
    match view {
        "shell" => Some(0),
        "sidebar" => Some(1),
        "transcript" => Some(2),
        "shell-notify" => Some(3),
        _ => None,
    }
}

pub(crate) fn record(view: &str) {
    if let Some(index) = slot(view) {
        COUNTS.with(|counts| counts[index].set(counts[index].get() + 1));
    }
}

/// Count for `view`: "shell", "sidebar", "transcript" or "shell-notify".
pub fn get(view: &str) -> u64 {
    slot(view).map_or(0, |index| COUNTS.with(|counts| counts[index].get()))
}
