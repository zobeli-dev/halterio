# Speed, idle cost and binary size, 2026-10-27

Baseline: `main` at `8a83dbd` (v0.2.0 + PR #41) with only the measurement tooling
added, built with the old release profile (thin LTO, opt-level 3). After: every
change below, built with the new release profile (fat LTO, one codegen unit,
opt-level "s"). Measured before rebasing onto PR #42 (automations). macOS 26 on an
M1 Pro (8 cores, 16 GB), ProMotion display, 1320×880 window at 2×, frosted
Halterio Dark, an isolated profile with 25 sessions and the bundled 80-section
replay (52 KB of Markdown, no API calls). The machine was shared with other
builds, so treat single-digit differences as noise.
[Raw summaries and binary hashes](performance/speed-and-size.json).

## Results

| Metric | Before | After | Change |
| --- | ---: | ---: | ---: |
| **Startup** (relaunch onto a chat, median of 8) | | | |
| Launch to first frame | 276 ms | 171 ms | −38% |
| Launch to the transcript painted | 398 ms | 272 ms | −32% |
| Launch to the workspace unobstructed (boot splash gone) | ~1009 ms¹ | 272 ms | −73% |
| **Frames**, UI main-thread CPU per drawn frame | | | |
| Reply streaming in (real app) | 4.62 ms | 2.83 ms | −39% |
| Reply streaming in (offscreen, same build profile)² | 5.57 ms (p50 4.19, p95 10.6) | 2.86 ms (p50 2.17, p95 6.3) | −49% |
| Scrolling the transcript | 3.56 ms | 3.84 ms | +8%³ |
| Pointer over the sidebar | 4.75 ms | 5.02 ms | +6%³ |
| UI CPU while streaming (all threads, % of a core) | 44.8% | 28.7% | −36% |
| Sidebar rebuilds while streaming (offscreen, 40 s)² | 1576 | 25 | −98% |
| **Idle**, chat open and focused, 30 s | | | |
| UI CPU | 0.96% | 0.02% | −98% |
| Engine CPU | 0.30% | 0.30% | 0% |
| UI + engine CPU | 1.26% | 0.32% | −75% |
| Frames drawn | 59 | 0 | −100% |
| **Memory** (physical footprint) | | | |
| UI, idle with the chat open | 141.9 MiB | 123.9 MiB | −13% |
| Engine, idle | 47.9 MiB | 42.2 MiB | −12% |
| UI, peak while streaming | 142.5 MiB | 140.8 MiB | −1% |
| **Release binaries** | | | |
| `halterio` (UI and CLI) | 158.4 MB | 110.2 MB | −30% |
| `halterio-engine` | 53.3 MB | 28.5 MB | −47% |
| Both | 211.7 MB | 138.7 MB | −34% |

With PR #42 (automations) merged in, the shipped release binaries are 113.0 MB and
30.7 MB.

Frame times are main-thread CPU (`proc_pidinfo`) divided by drawn frames. GPUI's
own frame duration includes waiting for the next drawable, so it reads 8.3 ms at
120 Hz before and after (p50 8.33 / 8.38 ms while streaming); the display rate was
never the limit. Launch `main` is 13 ms in both builds.

¹ The old build showed the boot splash until the engine was attached (329 ms) and
then faded it over its fixed 680 ms (`SPLASH_OUT` plus 30 ms); the new build never
shows it.
² `frame-bench`, offscreen, both thin LTO at opt-level 3: the code changes alone.
³ Opt-level "s": the same code at opt-level 3 measured 3.63 ms and 4.67 ms.

## What changed, and why

### Frames

- **The titlebar activity sweep drew in the shell's root view.** A GPUI animation asks
  for its next frame by notifying the view it renders in, so while any agent ran the
  shell was notified every frame, and its observers (the sidebar pane and the
  transcript) threw away their cached scenes and rebuilt at display rate. The sweep
  now renders in its own view.
- **The sidebar's working spinners rebuilt the whole sidebar 30 times a second.** GPUI
  marks every ancestor of a notified view dirty, and a re-rendering cached view
  re-renders everything under it, so the spinner's own cached view could not help.
  A working row now lays out an empty slot that records its bounds, clip and scroll
  fade while it paints; a small view painted right after the sidebar draws the cells
  there. With reduced motion the window is pixel-identical to before.
- **An idle caret blinked forever.** Each blink redraws the whole window. After 10 s
  without an edit or caret move it now rests solid (GTK's default timeout).

### Startup

- **The installed-font catalog was built on the main thread before the first window**:
  CoreText's family list (~47 ms) and parsing every system font file (~33 ms), for
  choices only the Appearance settings show. It is built on a thread now; startup
  waits for it only when a saved family is an installed one.
- **The engine attached after the window opened.** A running engine answers in about
  2 ms, but the continuation reached the main thread only after window creation and
  boot-splash frames. The bootstrap now starts first and, when Tokio already has the
  engine as the window is about to open, attaches it synchronously: the first frame
  shows the workspace, and the splash and its 650 ms fade-out never appear.

### Weak networks

- Registry pulls/pushes and diff sidecar publishes had no timeouts; their loops wait
  for each request, so a connection that died without a reset stalled them until
  restart. They share a 15 s connect / 30 s read-timeout client now.
- The 670 MB voice model download restarted a file from zero whenever a transfer
  dropped. It resumes with `Range` now, retries transient failures with backoff, and
  skips files already verified.
- HTTP clients accept gzip, so edge JSON crosses slow links compressed (Cloudflare
  compresses it for clients that accept it). Byte-range checkpoint resumes and the
  loopback streams opt out.

Already in place and unchanged: the app is local-first (CRDT docs and SQLite on
disk), so chats, history and local agents work offline; sends made offline are
saved and delivered later; the sidebar shows Offline / Reconnecting; edge transports
reconnect with backoff; image and GitHub fetches run off the UI thread with timeouts.

### Binary size

Fat LTO with one codegen unit, measured on the same code (real app):

| Release profile | `halterio` | engine | Streaming | Scroll | Hover | Transcript painted |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| thin LTO, opt-level 3 (before) | 158.4 MB | 53.3 MB | — | — | — | — |
| fat LTO, opt-level 3 | 131.1 MB | 38.4 MB | 2.65 ms | 3.63 ms | 4.67 ms | 274 ms |
| **fat LTO, opt-level "s"** | **110.2 MB** | **28.5 MB** | 2.83 ms | 3.84 ms | 5.02 ms | 272 ms |
| fat LTO, opt-level "z" | 94.8 MB | 21.4 MB | 4.07 ms | 5.34 ms | 7.69 ms | 383 ms |

"s" ships: frames within about 7% of opt-level 3 for a third less binary; "z" costs
50–65% per frame. `strip = true` (the same as `"symbols"`). The cost is link
time: about 18 minutes for both binaries on the M1 Pro, cold, so the Windows
release job gets 150 minutes and release-profile test runs use a `release-tests`
profile (the same opt-level, thin LTO). The mobile profiles keep opt-level 3.

What remains, by `__TEXT` section of the symbolized UI binary: 72 MB of Rust code;
ONNX Runtime (voice dictation) 12.5 MB of code; tree-sitter's 27 grammars 28 MB of
parse tables plus 2 MB of code; about 12 MB of embedded data (fonts, ICU
segmentation, icons, sounds). A check of every crate's direct dependencies
against its sources found two unused ones, now dropped (`anyhow` in
`halterio-rpc`, `loro-protocol` in `halterio-sync`); `windows-core` looks unused
but Windows COM macros expand to it. The heavy crates (ONNX Runtime, WebRTC,
Luau, wgpu, tree-sitter) are features, not bloat; the duplicated versions (two
`webpki-roots`, `png`, `notify`, …) are small. reqwest gained only `gzip`, whose
decoder GPUI already links.

### Layout

The shell already fits its columns to the window: as it narrows, the sidebar, the
right pane and Files drop out (least recently opened first) so the conversation keeps
300 pt. Chat, the new-session canvas and Settings were checked at 640×480, 900×600
and 1440×900 (2× captures from `sidebar-fixture`, which now takes
`HALTERIO_FIXTURE_SIZE=WxH`). The window minimum drops from 900×600 to 640×480, so the
app tiles into half of a small display. Halterio does not run on phones or tablets;
the planned mobile app is separate (`design/mobile-app.md`).

## Not changed

- `panic = "abort"`: Mermaid and Markdown rendering, zatex, voice jobs, visual models
  and source control catch panics, and Tokio turns a panicking task into an error
  instead of ending the process.
- UI memory is mostly GPU memory (two 2640×1760 drawables are 36 MB of IOSurface;
  Metal heaps and the blur passes most of the rest); the app heap is about 17 MB.
  Reducing it needs renderer changes in `vendor/gpui`.
- Scroll and hover frames are dominated by transcript layout, text shaping and the
  Metal present (which waits for a free drawable); hover rebuilds the sidebar
  because its rows fade.

## Follow-ups not done here

- **ONNX Runtime on demand.** Dictation downloads its 670 MB model on first use;
  loading ORT as a library fetched with it (`ort`'s `load-dynamic`) would take
  12.5 MB of code out of every install. It needs a pinned, verified download and
  library-validation handling once the app is notarized (plan item E2).
- **Grammars on demand.** The 27 tree-sitter grammars are 30 MB; loading rarely
  used ones lazily would need them outside the binary.
- **Running pill.** The sidebar's running-subagents pill animates in a cached view
  like the old spinner did, so it still rebuilds the sidebar while shown.
- **Hover.** A Shell-root tween notifies the shell each frame, so hover fades in
  the sidebar also rebuild the transcript; per-view fade invalidation would fix it.
- **Q1.** `perf-bench` produces the macOS baseline the performance budget asks for.

## Reproduction

Real app (needs Accessibility access; keep the window in front, the harness reruns a
phase that loses the foreground):

```sh
cargo build --release --locked -p halterio
node scripts/perf-bench.mjs target/release /tmp/halterio-bench
```

Offscreen frames (no window server):

```sh
PERF_CAPTURE_ONLY=1 node scripts/perf-bench.mjs target/release /tmp/frames
cargo build --release --locked -p halterio-ui --features resource-profile --example frame-bench
target/release/examples/frame-bench /tmp/frames/frames.json /tmp/frame-bench.json
```

Profiles: `cargo build --profile profiling -p halterio`, then
`PERF_PROFILE=1 node scripts/perf-bench.mjs target/profiling /tmp/prof` and
`scripts/samply-top.py /tmp/prof/ui.json --from START --to END` with a phase's
`startedAt`/`endedAt` from `summary.json`.
