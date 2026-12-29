# Performance budget, 2026-10-29

Plan item Q1 ([quality-of-life.md §3.1](design/quality-of-life.md#31-feel-and-trust-a-visible-performance-budget-q1-q2)).
The budgets live in [performance/budget.json](performance/budget.json);
`scripts/perf-budget.mjs` measures a release build and fails when one is exceeded.
Baseline: `main` at `2cda012` (v0.3.0 + PR #74), macOS 26 on an M1 Pro (8 cores,
16 GB), the machine shared with other work.
[Raw results](performance/budget-baseline.json).

## Budgets and the baseline

| Budget | Baseline | Budget | |
| --- | ---: | ---: | --- |
| Idle memory, UI + engine, 50 sessions (physical footprint) | 176.8 MiB | 250 MiB | ok |
| Idle CPU, window in the background, UI + engine | 0.51% | 1% of a core | ok |
| Cold start (no engine running) to the chat painted, median of 8 | 2,505 ms | 1,500 ms | **over** (520 ms since 2026-11-10, see Findings) |
| Memory growth over the soak, UI + engine | +17.4% (30 min) | 5% | **over** (+2.1% since 2026-11-10, see Findings) |
| Soak turns that did not complete | 0 | 0 | ok |
| Pointer over the sidebar, 300 sessions, main-thread CPU per frame | 42.0 ms (0.8.0) | 40.0 ms | **over** (36.5 ms when the budget was set; virtualizing the list is the proposed fix, see Findings) |
| Reply streaming, 300 sessions, main-thread CPU per frame | 5.6 ms (0.8.0) | 7.1 ms | ok |

The memory, CPU, cold-start and soak budgets are the targets proposed in the design
doc, kept as they are: two of them are over today, and those are bugs to fix, not
numbers to raise (see Findings). The two sidebar budgets are today's numbers plus 10%,
as the sidebar spec asks (§7). A relaunch onto a running engine is 434 ms to the chat
painted, so the cold-start budget only bites when the engine has to start too.

Physical footprint is what Activity Monitor shows as Memory; it counts compressed
memory, which resident size (RSS) misses. Harness processes (`claude`, `codex`, …)
are not counted.

## How each is measured

`perf-budget.mjs` runs `perf-bench.mjs` with 50 sessions in the sidebar and the
bundled replay (no API calls), then `frame-bench` three times with 300 sessions.

- **Idle memory:** UI + engine footprint after 30 s idle with the replayed chat open
  and focused (`idle` phase).
- **Background idle CPU:** UI + engine CPU over 30 s with Finder in front
  (`idle-background`).
- **Cold start:** the engine is stopped, so the app starts its own; from spawning the
  app to the first frame after the transcript arrived. Median of 8, after one run that
  warms the OS caches. `startup` keeps measuring relaunches onto a running engine.
  Each launch first records the Mac's idle CPU and load average (`top`), and the bench
  keeps the five busiest processes. Other work slows a cold start as much as a change
  can (0.11.0 read 2,087 ms with an Android emulator and builds running, 1,362 ms in a
  quieter A/B against 0.10.0's 1,407 ms), so a cold start over budget with less than
  `quietCpuIdlePercent` (50%) idle CPU reads **busy**, not over: re-run it with less
  running. `PERF_BUDGET_STRICT=1` fails on it, like a measurement that didn't run.
  The engine's share alone: `node scripts/engine-cold-start.mjs HALTERIO_ENGINE
  DATA_DIR [RUNS] [OUTPUT_DIR]` starts the background engine on a copy of a populated
  data directory and times its port, `EngineReady` (assembly done) and the first
  `WatchSessions` item, keeping each run's log.
- **Soak:** the window in the background; every 5 minutes a new session streams the
  replay and is deleted once it settles, so the growth is what the app keeps, not a
  longer transcript. UI and engine footprint every 10 s; growth compares the median of
  the five minutes before the one-hour mark with the median of the last five minutes.
  A shorter soak uses an eighth of its length instead of the hour. The baseline is a
  30-minute soak with a turn every 2 minutes; the release check runs the full 8 hours.
- **What the engine keeps per run, without a window:** `node scripts/engine-soak.mjs
  BIN OUTPUT_DIR [RUNS]` drives `halterio headless` (or a `halterio-engine`) alone
  through the soak's turns back to back: 50 chats, then a new chat streams the replay
  and is deleted, `RUNS` times, sampling the engine after each (footprint on macOS,
  anonymous RSS on Linux). Twenty runs take about 9 minutes, macOS or Linux, and need
  no foreground. On Linux, `SOAK_WRAP="heaptrack -o FILE" SOAK_KILL=1` profiles the
  engine and kills it at the end, so `heaptrack_print --print-leaks 1` lists what it
  still held; two runs of different lengths give what each run adds. The
  `run_retention` engine test bounds the live heap a deleted chat's run leaves (64 KiB).
- **Sidebar frames:** `frame-bench` offscreen (no window server, no focus to lose),
  main-thread CPU per drawn frame, median of three runs.

## Running it

Before each release ([releasing.md](guides/releasing.md)), on an unlocked Mac with the
display awake (the bench refuses to measure a window that isn't drawn):

```bash
cargo build --release --locked -p halterio
cargo build --profile release-tests -p halterio-ui --features resource-profile --example frame-bench
FRAME_BENCH=target/release-tests/examples/frame-bench PERF_SOAK_MINUTES=480 PERF_BUDGET_STRICT=1 \
  node scripts/perf-budget.mjs target/release /tmp/halterio-budget
```

Without `PERF_SOAK_MINUTES` the soak is skipped (about 20 minutes in all); without
`FRAME_BENCH`, the sidebar checks are. `PERF_BUDGET_STRICT=1` fails a check that didn't
run. `node scripts/perf-budget.mjs --check DIR` checks an earlier run again, for
example after editing the budgets.

In the app, Settings → About → Performance (Q2) shows the idle-memory and idle-CPU
budgets live, measured the same way, and warns in the titlebar after a minute over
either ([quality-of-life.md §3.1](design/quality-of-life.md#31-feel-and-trust-a-visible-performance-budget-q1-q2)).

There is no CI job. The design doc asked for a weekly macOS one, but a GitHub-hosted
macOS job stops after 6 hours (the soak is 8), one full run would use about 4,800 of
the 2,000 free macOS minutes a month (macOS bills 10×), and the bench needs
Accessibility access that hosted runners don't reliably grant. The numbers are also
machine-specific: compare runs on the same Mac.

## Findings

- **The engine kept about 2.3 MiB per run; fixed 2026-11-10.** Over the baseline
  soak its footprint rose from 50 to 84 MiB in 15 turns, in a straight line, while
  its RSS stayed at 50–60 MiB: the memory was allocated and never touched again, so
  macOS compressed it. The UI stayed flat (+0.4%). The cause: a finished turn parks
  Claude Code's CLI, with the chat's doc, for the 30-minute idle window, and deleting
  a chat didn't end that runtime, so each deleted soak chat kept its agent process
  and its doc (most of it Loro's string arena, refilled by every snapshot export)
  for half an hour. (So it was bounded by that window, the chats deleted in the last
  30 minutes, and the 220 MiB a day extrapolated from it was too high; the 30-minute
  soak saw all of it.) A heap profile (heaptrack on Linux, `scripts/engine-soak.mjs`)
  showed 2.45 MB of live heap per run, 33.6 of the 40.7 MB left after 16 runs in
  Loro's arena under `ChatPersistence::flush_sync`. Deleting a chat now ends its
  runtime, as deleting a project already did. On the same Mac (M1 Pro, load 6–8),
  `engine-soak.mjs` with 20 runs of `halterio headless`: 22 → 94 MiB before
  (2.65 MiB per run), 22 → 53 MiB after, flat at 45–56 MiB from the fourth run.
  Linux heap: 17 KB per run. The app's own soak (`perf-budget.mjs` with
  `PERF_SOAK_MINUTES=30 PERF_SOAK_INTERVAL_S=120`, as at the baseline; the build also
  had the cold-start fix below, load about 20 from other work): UI + engine **+2.1%**
  (budget 5%), the engine 54.4 → 55.4 MiB (+1.8%), the UI +3.7%, 15 turns, none
  failed.
- **A cold start waited on the main thread twice; changed 2026-12-10.** 0.11.0 read
  2,087 ms (over), but an A/B on the same Mac against 0.10.0 gave 1,362 vs 1,407 ms:
  load from other work (an Android emulator, builds; load 47–60), not a regression.
  The marks (`HALTERIO_STARTUP_TRACE=1`, now also `chats` and `select`) showed two
  waits. The app started its engine only once GPUI was up (about 350 ms in) and looked
  for its port every 150 ms, so it attached just after the check made before the window
  opens, and attaching waited for the window and its first frame (window 607, ready
  894 ms). And setting the menu bar right after the window made AppKit load Writing
  Tools and 493 libraries behind it (macOS 26, the Edit menu), about 200 ms of main
  thread before the chats frame could land (samply; `DYLD_PRINT_LIBRARIES=1`). Now the
  bootstrap starts first thing in `run_app` on the Tokio runtime (it starts the engine
  when nothing serves the port), polls every 10 ms for its first 3 s, and the menu bar
  is set once the first content shows (at most 2 s in). Dev builds (this Mac's swap
  couldn't link a fat-LTO build that day), 8 alternating cold starts each, load
  30–60% idle CPU: engine attached 336 vs 588 ms, ready before the window (412 vs
  1,239 ms, so no splash), chats 1,199 vs 1,430 ms, transcript **1,399 vs 1,506 ms**.
  What's left: the window itself (about 240 ms in `MacWindow::open`), and the watches
  subscribe from main-thread tasks, so the chats request goes out only once the window
  is up (about 300 ms more, the main thread mostly idle).
- **A cold start waits on the login shell again; open since 0.13.0 or before.** Release
  check of 0.14.0 (2026-12-29, one Mac, three runs, median of 8 each): 1,624, 1,613 and
  1,554 ms to the chat painted, over the 1,500 ms budget. 0.13.0 on the same Mac: 1,597
  and 1,601 ms, so 0.14.0 didn't add it. With `HALTERIO_NO_LOGIN_SHELL=1` it is 298 ms;
  the shell itself takes about 1.25 s there. The two probes named below still run after
  assembly, so another call waits; which one isn't known yet. 0.14.0 was released with
  it and says so in its notes.
- **A cold start waited on the user's login shell; fixed 2026-11-10.** At the
  baseline the engine listened and opened its docs store within 50 ms but logged
  "engine core assembled" 2.6 s later, and the transcript reached the UI right after;
  the UI is otherwise ready at about 340 ms. In 0.5.0 the wait was 1.7 s, with every
  thread idle: assembly built the harness update coordinator, whose constructor asked
  which agent CLIs are installed, and the first such probe resolves executables on the
  login shell's PATH, so it waits for the shell to start (2.1 s for `zsh -lic` on the
  benchmark Mac). Found by timing the engine alone (`engine-cold-start.mjs`: ready in
  87 ms with `HALTERIO_NO_LOGIN_SHELL=1`), then with a `$SHELL` that sleeps 4 s on a
  Linux sandbox and gdb on the waiting thread; the managed-adapter prewarm right
  after assembly waited the same way. Both now probe on the blocking pool after
  assembly; update rows start as Checking and the first check settles them. Engine
  ready, median of 8, same Mac and data directory (load 7–8): 1,681 ms before, 45 ms
  after. The app, cold start to the chat painted (`perf-budget.mjs`, median of 8,
  before and after in one session, load 6–24 from other work): **2,013 ms before,
  520 ms after**; the transcript now reaches the UI at 399 ms instead of 1,974 ms. A
  relaunch onto a running engine: 415 ms before, 384 ms after.
- **The sidebar costs CPU per session.** With 300 sessions, a pointer over the sidebar
  costs 36.5 ms of main-thread CPU per frame (6.2 ms with 25), over a 60 Hz frame. The
  session list is a plain scrolling `div`, so every row is laid out whenever the
  sidebar renders, and a row's hover fade re-renders it every frame. Virtualizing the
  list would make the cost independent of the session count; lower the budget when it
  lands.
