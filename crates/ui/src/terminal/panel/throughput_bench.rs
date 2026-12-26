//! Terminal output throughput (IM19 measurement): the output of
//! `yes | head -200000` (200,000 `y` lines, CRLF as a PTY sends them) fed to
//! a panel in 4 KiB chunks, the way stream frames arrive, with a frame drawn
//! every 16 chunks. Ignored by default; run it with
//!
//! `cargo test -p halterio-ui --lib throughput_bench -- --ignored --nocapture --test-threads=1`
//!
//! and compare against the same file on the base commit (drop the
//! `find_output` and `link_output` hook lines there).

use std::time::Instant;

use super::*;

const LINES: usize = 200_000;
const CHUNK: usize = 4096;
const CHUNKS_PER_FRAME: usize = 16;

fn run(find_query: Option<&str>, cx: &mut gpui::TestAppContext) -> (f64, f64) {
    cx.update(|cx| {
        halterio_editor::init(cx);
        cx.set_global(Theme::default());
    });
    let (panel, cx) = cx.add_window_view(|_, cx| {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.selected_chat = Some("chat".into());
            state
        });
        let mut panel = TerminalPanel::new(state, cx);
        panel.reserve_tab_for_chat("chat".into(), "Shell", cx);
        panel
    });
    cx.update(|window, cx| window.draw(cx).clear());
    if let Some(query) = find_query {
        panel.update_in(cx, |panel, window, cx| {
            panel.open_find(window, cx);
            panel.set_find_query(query, cx);
        });
    }
    let data = "y\r\n".repeat(LINES).into_bytes();
    let key = panel.read_with(cx, |panel, cx| panel.active_tab(cx).unwrap().key);
    let mut feed_time = 0.0;
    let started = Instant::now();
    for (ix, chunk) in data.chunks(CHUNK).enumerate() {
        let fed = Instant::now();
        panel.update(cx, |panel, cx| {
            if let Some(tab) = panel.tab_mut("chat", key) {
                tab.emulator.feed(chunk);
            }
            // The IM19 hooks apply_stream_event runs after each Data frame.
            panel.find_output(key, cx);
            panel.link_output(key, cx);
            cx.notify();
        });
        feed_time += fed.elapsed().as_secs_f64();
        if ix % CHUNKS_PER_FRAME == CHUNKS_PER_FRAME - 1 {
            // A frame's worth of wall time passes, so timers (the find
            // refresh) fire about as often as they would live.
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(16));
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear());
        }
    }
    // Let a pending find refresh land (a search over the full 10,000-line
    // scrollback) and draw it, inside the timed run.
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear());
    let elapsed = started.elapsed().as_secs_f64();
    if find_query.is_some() {
        let label = panel.read_with(cx, |panel, cx| panel.find_label(cx));
        println!("find after the run: {label:?}");
    }
    (elapsed, feed_time)
}

fn report(label: &str, (total, feed): (f64, f64)) {
    let mb = (LINES * 3) as f64 / 1_000_000.0;
    println!(
        "throughput {label}: {total:.3} s total ({:.0} lines/s, {:.2} MB/s), feed path {feed:.3} s",
        LINES as f64 / total,
        mb / total,
    );
}

#[gpui::test]
#[ignore]
fn throughput_bench(cx: &mut gpui::TestAppContext) {
    report("idle", run(None, cx));
}

#[gpui::test]
#[ignore]
fn throughput_bench_find_open(cx: &mut gpui::TestAppContext) {
    report("find open", run(Some("y"), cx));
}
