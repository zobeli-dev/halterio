#!/usr/bin/env node
// macOS end-to-end performance bench. Node >=22, Xcode CLT, Accessibility access.
// Usage: node scripts/perf-bench.mjs BIN_DIR OUTPUT_DIR
// BIN_DIR holds a release `halterio` and `halterio-engine`. One isolated engine
// and profile; the bundled replay fixture streams the reply (no API calls).
//
// Phases, in order, with GPUI frame durations (ZED_MEASUREMENTS=1) and
// UI + engine counters for each:
//   idle-empty   chat open, nothing happening
//   stream       the 52 KB, 80-section replay streaming in
//   scroll       trackpad-style scrolling up and down the finished transcript
//   hover        the pointer sweeping the sidebar rows
//   idle         the populated chat, no input (idle CPU, wakeups, footprint)
//   idle-background  the same with Finder in front (the window unfocused)
//   startup      PERF_STARTUP_RUNS relaunches onto the populated chat
//   soak         PERF_SOAK_MINUTES (off by default) with the window in the
//                background: every PERF_SOAK_INTERVAL_S (300) a new session
//                streams the replay and is deleted once it settles; UI and
//                engine memory are sampled every 10 s (soak.json)
// PERF_SESSIONS sets how many sessions the sidebar lists (default 25).
// CPU percentages are of one core.
// Keep the display awake and the app window in front for the whole run (the
// soak excepted).
import { spawn, execFileSync, execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { mkdirSync, readFileSync, writeFileSync, existsSync, copyFileSync } from 'node:fs';
import { resolve, join } from 'node:path';
import { createHash, randomUUID } from 'node:crypto';
import { setTimeout as sleep } from 'node:timers/promises';
import { createServer } from 'node:net';
import { fileURLToPath } from 'node:url';
import { createInterface } from 'node:readline';

const here = p => fileURLToPath(new URL(p, import.meta.url));
const [binArg, outArg] = process.argv.slice(2);
if (!binArg || !outArg) throw Error('Usage: perf-bench.mjs BIN_DIR OUTPUT_DIR');
const output = resolve(outArg);
if (existsSync(output)) throw Error('Use a new output directory');
mkdirSync(`${output}/bin`, { recursive: true });
const startupRuns = Number(process.env.PERF_STARTUP_RUNS ?? 8);
const idleMs = Number(process.env.PERF_IDLE_MS ?? 30000);
const sessions = Number(process.env.PERF_SESSIONS ?? 25);
const soakMinutes = Number(process.env.PERF_SOAK_MINUTES ?? 0);
const soakIntervalMs = 1000 * Number(process.env.PERF_SOAK_INTERVAL_S ?? 300);
for (const [name, value] of Object.entries({ sessions, soakMinutes, soakIntervalMs })) {
  if (!Number.isFinite(value) || value < 0) throw Error(`Invalid ${name}`);
}
if (sessions < 1) throw Error('PERF_SESSIONS must be at least 1');

// Immutable copies: a concurrent cargo build must not swap binaries mid-run.
const binaries = {};
for (const name of ['halterio', 'halterio-engine']) {
  copyFileSync(join(resolve(binArg), name), `${output}/bin/${name}`);
  execFileSync('chmod', ['+x', `${output}/bin/${name}`]);
  binaries[name] = createHash('sha256').update(readFileSync(`${output}/bin/${name}`)).digest('hex');
}
const app = `${output}/bin/halterio`;
const stat = `${output}/stat`, windowTool = `${output}/window`, input = `${output}/input`;
execFileSync('xcrun', ['clang', '-O2', here('./macos-resource-stat.c'), '-o', stat]);
execFileSync('swiftc', ['-O', here('./macos-profile-window.swift'), '-o', windowTool]);
execFileSync('swiftc', ['-O', here('./macos-perf-input.swift'), '-o', input]);
// Fails closed on a locked or sleeping display; a capture draws no window.
if (process.env.PERF_CAPTURE_ONLY !== '1') execFileSync(windowTool);

const server = createServer();
await new Promise(r => server.listen(0, '127.0.0.1', r));
const port = server.address().port;
await new Promise(r => server.close(r));
const dataDir = `${output}/data`, cwd = `${output}/project`;
mkdirSync(dataDir);
mkdirSync(cwd);
execFileSync('git', ['init', '-q', cwd]);
writeFileSync(`${dataDir}/composer-defaults.json`, JSON.stringify({
  harness: 'claude-code', modelByHarness: { 'claude-code': { id: 'claude-haiku-4-5', label: 'Haiku' } },
  modelLabels: { 'claude-haiku-4-5': 'Haiku' }, reasoning: null,
}));
// A returning user: setup done, the default frosted window.
writeFileSync(`${dataDir}/ui-settings.json`, JSON.stringify({ onboardingCompleted: true, surface: 'frosted' }));
const env = { ...process.env, HALTERIO_IPC_PORT: String(port), HALTERIO_DATA_DIR: dataDir,
  HALTERIO_HARNESS: 'claude-code', HALTERIO_FRAME_STATS: process.env.PERF_FRAME_STATS ?? '0', RUST_LOG: 'warn',
  HALTERIO_DISABLE_NOTIFICATIONS: '1', HALTERIO_DISABLE_SOUND: '1', HALTERIO_AUTO_UPDATE: '0',
  CLAUDE_CODE_EXECUTABLE: here('./replay-claude.py'),
  HALTERIO_REPLAY_JOURNAL: here('./fixtures/resource-stream.jsonl') };
for (const key of ['HALTERIO_EDGE_TOKEN', 'HALTERIO_ORG_ID', 'ZED_MEASUREMENTS', 'HALTERIO_STARTUP_TRACE']) delete env[key];

// Never block the event loop while the app runs: its stderr (frame lines)
// must keep draining, or a full pipe stalls the UI thread mid-measurement.
const run = promisify(execFile);
const counters = async pid => {
  try { return JSON.parse((await run(stat, [String(pid)])).stdout)[0] ?? null; } catch { return null; }
};
// Wall-clock time, the app's startup marks' clock: timeOrigin + performance.now()
// drifts from it by tens of milliseconds over a long run.
const now = () => Date.now();
const percentile = (sorted, p) => sorted.length ? sorted[Math.min(sorted.length - 1, Math.floor(p * sorted.length))] : null;
const frameStats = list => {
  const ms = list.map(f => f.ms).sort((a, b) => a - b);
  const sum = ms.reduce((a, b) => a + b, 0);
  return { frames: ms.length, meanMs: ms.length ? sum / ms.length : null, p50Ms: percentile(ms, 0.5),
    p95Ms: percentile(ms, 0.95), p99Ms: percentile(ms, 0.99), maxMs: ms.at(-1) ?? null, totalMs: sum };
};
const durationMs = text => {
  const m = text.match(/^([\d.]+)(ns|µs|us|ms|s)$/);
  if (!m) return null;
  return Number(m[1]) * { ns: 1e-6, µs: 1e-3, us: 1e-3, ms: 1, s: 1000 }[m[2]];
};

// PERF_PROFILE=1 runs each UI launch under samply (OUTPUT_DIR/NAME.json, for
// scripts/samply-top.py); `pid` is then the app inside it, not samply.
const profiling = process.env.PERF_PROFILE === '1';
const children = [];
function launch(args, name, extra = {}) {
  const [command, argv] = profiling && name !== 'engine'
    ? ['samply', ['record', '--save-only', '--unstable-presymbolicate', '-o', `${output}/${name}.json`, '--', app, ...args]]
    : [app, args];
  const child = spawn(command, argv, { env: { ...env, ...extra }, detached: true, stdio: ['ignore', 'ignore', 'pipe'] });
  children.push(child);
  child.appPid = child.pid;
  child.frames = [];
  child.marks = {};
  const log = [];
  createInterface({ input: child.stderr }).on('line', line => {
    const at = now();
    const frame = line.match(/^frame duration: (\S+)$/);
    if (frame) { child.frames.push({ at, ms: durationMs(frame[1]) }); return; }
    const mark = line.match(/^halterio-startup (\S+) ([\d.]+)$/);
    if (mark) { child.marks[mark[1]] ??= Number(mark[2]); return; }
    log.push(line);
  });
  child.on('exit', () => writeFileSync(`${output}/${name}.log`, log.join('\n')));
  return child;
}
async function appPid(child) {
  if (!profiling) return child.pid;
  for (let attempt = 0; attempt < 200; attempt++) {
    try { return Number((await run('pgrep', ['-P', String(child.pid)])).stdout.trim().split('\n')[0]); }
    catch { await sleep(10); }
  }
  throw Error('profiled app did not start');
}
async function stop(child) {
  if (child.exitCode != null) return;
  const exited = new Promise(r => child.once('exit', r));
  try {
    // samply saves its profile once the app it runs has exited.
    if (child.pid !== child.appPid) process.kill(child.appPid, 'SIGTERM');
    else process.kill(-child.pid, 'SIGTERM');
  } catch { return; }
  await Promise.race([exited, sleep(profiling ? 60000 : 5000)]);
  try { process.kill(-child.pid, 'SIGKILL'); } catch { /* exited */ }
}
// Engines a UI started on its own (cold starts), beside this run's app copy.
async function stopSpawnedEngines() {
  const pattern = `${output}/bin/halterio-engine`;
  try { await run('pkill', ['-f', pattern]); } catch { return; /* none running */ }
  for (let attempt = 0; attempt < 100; attempt++) {
    try { await run('pgrep', ['-f', pattern]); } catch { return; }
    await sleep(100);
  }
  try { await run('pkill', ['-9', '-f', pattern]); } catch { /* exited */ }
}

const engine = launch(['headless'], 'engine');
let ws, transcript = [], streamError, id = 0;
const pending = new Map();
function apply(frame) {
  if (frame.reset) { transcript = frame.reset; return; }
  for (const remove of frame.remove ?? []) transcript = transcript.filter(e => e.id !== remove);
  for (const { entry, after } of frame.upsert ?? []) {
    transcript = transcript.filter(e => e.id !== entry.id);
    transcript.splice(after == null ? 0 : transcript.findIndex(e => e.id === after) + 1, 0, entry);
  }
  for (const append of frame.append ?? []) {
    const part = transcript.find(e => e.id === append.entry)?.parts.find(p => p.id === append.part);
    if (!part || typeof part.text !== 'string') throw Error('Append without text part');
    part.text += append.text;
  }
}
const summary = { binaries, startupRuns, idleMs, sessions, phases: {}, startup: [] };
class CaptureDone extends Error {}
try {
  for (let attempt = 0; attempt < 120 && ws?.readyState !== WebSocket.OPEN; attempt++) {
    if (engine.exitCode != null) throw Error('Engine exited; see engine.log');
    try {
      const token = readFileSync(`${dataDir}/ipc/ipc-token`, 'utf8').trim();
      ws = new WebSocket(`ws://127.0.0.1:${port}`, { headers: { authorization: `Bearer ${token}` } });
      await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
    } catch { await sleep(250); }
  }
  if (ws?.readyState !== WebSocket.OPEN) throw Error('IPC startup timed out');
  ws.onmessage = event => {
    const frame = JSON.parse(event.data);
    const request = pending.get(frame.id);
    if ('err' in frame) { request?.reject(Error(JSON.stringify(frame.err))); return; }
    if ('ok' in frame) { pending.delete(frame.id); request?.resolve(frame.ok); }
    if ('item' in frame) { try { request?.item?.(frame.item); } catch (error) { streamError = error; } }
  };
  const call = (method, params) => new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(Error(`${method} timed out`)), 30000);
    pending.set(++id, { resolve: v => { clearTimeout(timer); resolve(v); }, reject: e => { clearTimeout(timer); reject(e); } });
    ws.send(JSON.stringify({ id, method, params }));
  });
  await call('EngineReady', {});
  const { deviceId } = await call('LocalDevice', {});
  const spaceId = randomUUID(), chatId = randomUUID();
  await call('Mutate', { op: 'createSpace', spaceId, deviceId, path: cwd });
  await call('Mutate', { op: 'createChat', chatId, spaceId,
    config: { harness: 'claude-code', model: 'claude-haiku-4-5', reasoning: null, sandbox: 'workspace-write' } });
  await call('Mutate', { op: 'renameChat', chatId, title: 'Performance bench' });
  // A sidebar with some history, as in daily use.
  for (let index = 0; index < sessions - 1; index++) {
    const other = randomUUID();
    await call('Mutate', { op: 'createChat', chatId: other, spaceId });
    await call('Mutate', { op: 'renameChat', chatId: other, title: `Earlier conversation ${index + 1}` });
  }
  // Every transcript frame, for the offscreen frame benchmark
  // (crates/ui/examples/frame-bench.rs). Clone first: apply() mutates.
  const captured = [];
  pending.set(++id, { reject: e => { streamError = e; },
    item: frame => { captured.push({ at: Date.now(), frame: structuredClone(frame) }); apply(frame); } });
  ws.send(JSON.stringify({ id, method: 'WatchDocMessages', params: { chatId } }));
  const replay = async () => {
    await call('QueueCommand', { chatId, command: { kind: 'run', messageId: randomUUID(), request: {
      prompt: 'Replay', model: 'haiku', reasoning: null, modelOptions: {}, cwd,
      sandbox: 'workspace-write', autoApprove: true, resume: null } } });
    const deadline = now() + 240000;
    for (;;) {
      await sleep(250);
      if (streamError) throw streamError;
      const reply = transcript.filter(e => e.role === 'assistant').at(-1);
      if (reply && reply.status !== 'streaming') {
        if (reply.status !== 'complete') throw Error('Replay did not complete');
        break;
      }
      if (now() > deadline) throw Error('Replay timed out');
    }
    writeFileSync(`${output}/frames.json`, JSON.stringify(captured));
  };
  // PERF_CAPTURE_ONLY=1: no UI, just the engine's frames for the replay.
  if (process.env.PERF_CAPTURE_ONLY === '1') {
    await replay();
    console.log(`${output}/frames.json: ${captured.length} frames`);
    throw new CaptureDone();
  }
  const locator = createHash('sha256').update(`Local\0device:${deviceId}`).digest('hex').slice(0, 16);
  const link = `halterio://open/chat/${chatId}?workspace=${locator}`;
  const trace = { ZED_MEASUREMENTS: '1', HALTERIO_STARTUP_TRACE: '1' };

  // Wait until the UI draws at most the caret blink's ~2 fps over `windowMs`
  // (it paces revealed text and settles springs after the engine is done).
  const quiet = async (windowMs = 2000, limitMs = 90000) => {
    const limit = now() + limitMs;
    const started = now();
    while (now() < limit) {
      const recent = ui.frames.filter(f => f.at > now() - windowMs).length;
      if (now() - started >= windowMs && recent <= windowMs / 400) return;
      await sleep(50);
    }
    throw Error('UI never went quiet');
  };
  // `open -a` needs no Automation permission, unlike AppleScript's activate.
  const toBackground = async () => {
    await run('open', ['-a', 'Finder']);
    await sleep(1500);
    try { await run(windowTool, [String(ui.appPid), '--check']); }
    catch { return; }
    throw Error('Halterio stayed in front after activating Finder');
  };
  let ui = launch([link], 'ui', trace);
  ui.appPid = await appPid(ui);
  await sleep(2500);
  await run(windowTool, [String(ui.appPid)]);
  await sleep(2500);
  await quiet();
  // Other apps can take the foreground mid-phase (an inactive GPUI window
  // throttles to 30 fps and stops the caret). Such a phase is discarded,
  // the window brought back and the phase rerun; `once` phases cannot rerun.
  // `background` phases put Finder in front first and don't need the focus.
  const phase = async (name, body, { once = false, background = false } = {}) => {
    for (let attempt = 1; ; attempt++) {
      if (background) await toBackground();
      const before = { at: now(), ui: await counters(ui.appPid), engine: await counters(engine.pid), frames: ui.frames.length };
      let peak = before.ui?.footprintMiB ?? 0, lostFocus = null;
      const sampler = setInterval(async () => {
        peak = Math.max(peak, (await counters(ui.appPid))?.footprintMiB ?? 0);
        if (background) return;
        try { await run(windowTool, [String(ui.appPid), '--check']); }
        catch (error) { lostFocus ??= error.stderr?.toString().trim() || error.message; }
      }, 250);
      try { await body(); await sleep(300); } finally { clearInterval(sampler); }
      const after = { at: now(), ui: await counters(ui.appPid), engine: await counters(engine.pid) };
      if (lostFocus) {
        console.error(`${name}: attempt ${attempt} discarded (${lostFocus})`);
        if (once || attempt >= 5) throw Error(`${name}: ${lostFocus}`);
        await sleep(3000);
        await run(windowTool, [String(ui.appPid)]);
        await sleep(1000);
        await quiet();
        continue;
      }
      const seconds = (after.at - before.at) / 1000;
      const cpu = key => 100 * (after[key].cpuSeconds - before[key].cpuSeconds) / seconds;
      const frames = ui.frames.slice(before.frames);
      // GPUI's frame duration includes waiting on the next drawable, so it
      // quantizes to the display interval; main-thread CPU per drawn frame is
      // the work itself.
      const mainCpuMs = 1000 * (after.ui.mainCpuSeconds - before.ui.mainCpuSeconds);
      summary.phases[name] = { seconds, ...frameStats(frames), fps: frames.length / seconds,
        mainCpuMsPerFrame: frames.length ? mainCpuMs / frames.length : null,
        uiMainCpuPercent: mainCpuMs / 10 / seconds,
        uiCpuPercent: cpu('ui'), engineCpuPercent: cpu('engine'),
        uiWakeupsPerSecond: (after.ui.idleWakeups - before.ui.idleWakeups) / seconds,
        uiFootprintMiB: after.ui.footprintMiB, uiPeakFootprintMiB: Math.max(peak, after.ui.footprintMiB),
        engineFootprintMiB: after.engine.footprintMiB, uiRssMiB: after.ui.rssMiB, engineRssMiB: after.engine.rssMiB,
        engineWakeupsPerSecond: (after.engine.idleWakeups - before.engine.idleWakeups) / seconds,
        startedAt: before.at, endedAt: after.at, attempts: attempt };
      console.error(`${name}: ${JSON.stringify(summary.phases[name])}`);
      if (process.env.PERF_SCREENSHOTS === '1') {
        const [windowId] = (await run(input, [String(ui.appPid), 'bounds'])).stdout.trim().split(' ');
        await run('screencapture', ['-x', '-o', '-l', windowId, `${output}/${name}.png`]);
      }
      return;
    }
  };
  await phase('idle-empty', () => sleep(15000));
  await phase('stream', async () => {
    await replay();
    // Through the end of the paced reveal.
    await quiet();
  }, { once: true });
  summary.replyBytes = Buffer.byteLength(transcript.filter(e => e.role === 'assistant')
    .flatMap(e => e.parts).map(p => p.text ?? '').join(''));
  await sleep(2000);
  await quiet();
  await phase('scroll', async () => {
    for (let round = 0; round < 2; round++) {
      await run(input, [String(ui.appPid), 'scroll', '40', '120', '8']);
      await run(input, [String(ui.appPid), 'scroll', '-40', '120', '8']);
    }
    await quiet(1000);
  });
  await quiet();
  await phase('hover', async () => {
    await run(input, [String(ui.appPid), 'hover', '240', '8']);
    await quiet(1000);
  });
  await sleep(2000);
  await quiet();
  await phase('idle', () => sleep(idleMs));
  await phase('idle-background', () => sleep(idleMs), { background: true });
  await stop(ui);

  // Relaunches onto the populated chat. The first run warms the OS caches.
  // `cold` runs stop the engine first, so the UI starts its own.
  // How busy the Mac is just before a launch: other work slows a startup as
  // much as any change does (an emulator and a build once read as a 40% cold
  // start regression). `top`'s second sample is the last second's.
  const machineLoad = async () => {
    const out = (await run('top', ['-l', '2', '-n', '0', '-s', '1'])).stdout;
    const idle = [...out.matchAll(/CPU usage:.*?([\d.]+)% idle/g)].at(-1)?.[1];
    const load = [...out.matchAll(/Load Avg: ([\d.]+)/g)].at(-1)?.[1];
    return { cpuIdlePercent: idle == null ? null : Number(idle), loadAverage: load == null ? null : Number(load) };
  };
  const busiest = async () => (await run('ps', ['-Ao', 'pcpu,comm', '-r'])).stdout.trim().split('\n').slice(1, 6)
    .map(line => line.trim().match(/^([\d.]+)\s+(.*)$/)).filter(Boolean)
    .map(([, cpu, command]) => ({ cpuPercent: Number(cpu), command: command.split('/').pop() }));
  const launches = async (rows, { cold = false } = {}) => { for (let launchIndex = 0; launchIndex <= startupRuns; launchIndex++) {
    const machine = await machineLoad();
    await sleep(400);
    if (cold) await stopSpawnedEngines();
    const spawnedAt = now();
    ui = launch([link], `${cold ? 'cold' : 'startup'}-${launchIndex}`, trace);
    ui.appPid = await appPid(ui);
    const deadline = spawnedAt + 30000;
    while (now() < deadline && !(ui.marks.transcript && ui.frames.some(f => f.at > ui.marks.transcript + 1))) {
      await sleep(5);
    }
    await sleep(1500);
    const footprint = (await counters(ui.appPid))?.footprintMiB;
    await stop(ui);
    const since = t => (t == null ? null : t - spawnedAt);
    const firstFrame = ui.frames[0]?.at;
    const contentFrame = ui.frames.find(f => f.at > (ui.marks.transcript ?? Infinity))?.at;
    const row = { run: launchIndex, firstFrameMs: since(firstFrame), contentFrameMs: since(contentFrame),
      ...Object.fromEntries(Object.entries(ui.marks).map(([k, v]) => [`${k}Ms`, since(v)])),
      footprintMiB: footprint, firstFrameDrawMs: ui.frames[0]?.ms, ...machine };
    console.error(`${cold ? 'cold' : 'startup'} ${JSON.stringify(row)}`);
    if (launchIndex > 0) rows.push(row);
  } };
  const medians = rows => Object.fromEntries(['mainMs', 'run-appMs', 'app-runMs', 'fontsMs', 'windowMs',
    'engine-attachedMs', 'firstFrameMs', 'readyMs', 'chatsMs', 'selectMs', 'transcriptMs', 'contentFrameMs',
    'firstFrameDrawMs', 'footprintMiB', 'cpuIdlePercent', 'loadAverage']
    .map(key => {
      const values = rows.map(r => r[key]).filter(v => v != null).sort((a, b) => a - b);
      return [key, values.length ? values[Math.floor(values.length / 2)] : null];
    }));
  // The window in the background all along; a new session every interval
  // streams the replay and is deleted once it settles, so growth is what the
  // app keeps, not a longer transcript. Growth compares the median of the
  // five minutes before the warm-up mark (an hour, or an eighth of a shorter
  // soak) with the median of the last five.
  const soak = async () => {
    ui = launch([link], 'soak');
    ui.appPid = await appPid(ui);
    await sleep(2500);
    await run(windowTool, [String(ui.appPid)]);
    await sleep(2500);
    await toBackground();
    const outcomes = new Map();
    pending.set(++id, { reject: e => { streamError = e; }, item: list => {
      for (const session of Array.isArray(list) ? list : Object.values(list ?? {})) {
        if (session?.chatId && session.lastTurnOutcome) outcomes.set(session.chatId, session.lastTurnOutcome);
      }
    } });
    ws.send(JSON.stringify({ id, method: 'WatchSessions', params: {} }));
    const samples = [], started = now(), end = started + soakMinutes * 60000;
    const sample = async () => {
      const [uiCounters, engineCounters] = await Promise.all([counters(ui.appPid), counters(engine.pid)]);
      if (uiCounters && engineCounters) samples.push({ at: now() - started, ui: uiCounters, engine: engineCounters });
    };
    const sampler = setInterval(sample, 10000);
    let turns = 0, failures = 0;
    try {
      await sample();
      while (now() < end) {
        const turnStarted = now(), chat = randomUUID();
        await call('Mutate', { op: 'createChat', chatId: chat, spaceId,
          config: { harness: 'claude-code', model: 'claude-haiku-4-5', reasoning: null, sandbox: 'workspace-write' } });
        await call('Mutate', { op: 'renameChat', chatId: chat, title: `Soak ${turns + 1}` });
        await call('QueueCommand', { chatId: chat, command: { kind: 'run', messageId: randomUUID(), request: {
          prompt: 'Replay', model: 'haiku', reasoning: null, modelOptions: {}, cwd,
          sandbox: 'workspace-write', autoApprove: true, resume: null } } });
        const deadline = now() + 240000;
        while (!outcomes.has(chat) && now() < deadline) {
          if (streamError) throw streamError;
          if (ui.exitCode != null || engine.exitCode != null) throw Error('A process exited during the soak');
          await sleep(500);
        }
        if (outcomes.get(chat)?.status !== 'completed') failures++;
        await sleep(2000);
        await call('Mutate', { op: 'deleteChat', chatId: chat });
        outcomes.delete(chat);
        turns++;
        console.error(`soak: turn ${turns} at ${((now() - started) / 60000).toFixed(1)} min, ` +
          `UI ${samples.at(-1)?.ui.footprintMiB.toFixed(1)} MiB, engine ${samples.at(-1)?.engine.footprintMiB.toFixed(1)} MiB`);
        await sleep(Math.max(0, Math.min(end, turnStarted + soakIntervalMs) - now()));
      }
      await sample();
    } finally {
      clearInterval(sampler);
      writeFileSync(`${output}/soak.json`, JSON.stringify(samples));
    }
    await stop(ui);
    const warmupMs = Math.min(60, soakMinutes / 8) * 60000, windowMs = Math.min(5 * 60000, warmupMs);
    const last = samples.at(-1), first = samples[0];
    const middle = values => values.sort((a, b) => a - b)[Math.floor(values.length / 2)] ?? null;
    const between = (from, to, value) => middle(samples.filter(s => s.at >= from && s.at <= to).map(value));
    const result = { minutes: soakMinutes, intervalSeconds: soakIntervalMs / 1000, turns, failures,
      warmupMinutes: warmupMs / 60000, samples: samples.length };
    for (const [name, value] of Object.entries({
      ui: s => s.ui.footprintMiB, engine: s => s.engine.footprintMiB,
      total: s => s.ui.footprintMiB + s.engine.footprintMiB,
    })) {
      const warm = between(warmupMs - windowMs, warmupMs, value), final = between(last.at - windowMs, last.at, value);
      result[name] = { warmFootprintMiB: warm, endFootprintMiB: final,
        peakFootprintMiB: Math.max(...samples.map(value)), growthPercent: 100 * (final - warm) / warm };
    }
    for (const name of ['ui', 'engine']) {
      result[name].cpuPercent = 100 * (last[name].cpuSeconds - first[name].cpuSeconds) / ((last.at - first.at) / 1000);
    }
    console.error(`soak: ${JSON.stringify(result)}`);
    return result;
  };

  await launches(summary.startup);
  summary.startupMedian = medians(summary.startup);

  if (soakMinutes > 0) summary.soak = await soak();

  // Last, because it ends the bench's own engine and IPC connection.
  if (process.env.PERF_COLD_STARTUP !== '0') {
    ws.close();
    await stop(engine);
    summary.coldStartup = [];
    summary.coldStartupBusiest = await busiest();
    await launches(summary.coldStartup, { cold: true });
    await stopSpawnedEngines();
    summary.coldStartupMedian = medians(summary.coldStartup);
  }
  writeFileSync(`${output}/summary.json`, JSON.stringify(summary, null, 2));
  console.log(JSON.stringify(summary, null, 2));
} catch (error) {
  if (!(error instanceof CaptureDone)) throw error;
} finally {
  ws?.close();
  for (const child of children.reverse()) await stop(child);
  // The UI may have started a background engine of its own; reap anything
  // still running from this run's binaries.
  try { execFileSync('pkill', ['-f', `${output}/bin/`]); } catch { /* none */ }
}
