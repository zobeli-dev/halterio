#!/usr/bin/env node
// Engine-only soak: what the engine keeps per agent run, in minutes instead of
// perf-bench's half-hour soak, and without a window (macOS or Linux).
// Usage: node scripts/engine-soak.mjs BIN OUTPUT_DIR [RUNS=20]
// BIN is a `halterio` (run as `halterio headless`, the engine perf-bench
// measures) or a `halterio-engine`. With 50 chats in the sidebar, each run
// creates a chat, streams the bundled replay into it (no API calls), deletes
// it once the turn settles, and samples the engine: physical footprint on
// macOS, anonymous RSS plus swap on Linux. Writes OUTPUT_DIR/runs.jsonl and
// OUTPUT_DIR/summary.json (`slopeMiBPerRun`: least squares from run 3 on).
//   SOAK_WRAP="heaptrack -o FILE"  run the engine under a profiler (Linux)
//   SOAK_KILL=1      SIGKILL the engine at the end, so a heap profile lists
//                    what it still held as leaked
//   SOAK_SETTLE_MS   wait after each delete before sampling (3000)
import { spawn, execFileSync, execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { mkdirSync, readFileSync, writeFileSync, existsSync, copyFileSync, appendFileSync } from 'node:fs';
import { basename, resolve } from 'node:path';
import { randomUUID } from 'node:crypto';
import { setTimeout as sleep } from 'node:timers/promises';
import { createServer } from 'node:net';
import { fileURLToPath } from 'node:url';

const here = p => fileURLToPath(new URL(p, import.meta.url));
const [binArg, outArg, runsArg] = process.argv.slice(2);
if (!binArg || !outArg) throw Error('Usage: engine-soak.mjs BIN OUTPUT_DIR [RUNS]');
const output = resolve(outArg);
if (existsSync(output)) throw Error('Use a new output directory');
mkdirSync(`${output}/bin`, { recursive: true });
const runs = Number(runsArg ?? 20);
if (!Number.isInteger(runs) || runs < 4) throw Error('RUNS must be an integer of at least 4');
const linux = process.platform === 'linux';
// A copy: a concurrent cargo build must not swap the binary mid-run.
const bin = `${output}/bin/${basename(binArg)}`;
copyFileSync(resolve(binArg), bin);
execFileSync('chmod', ['+x', bin]);
const headless = basename(binArg) === 'halterio';
const stat = `${output}/stat`;
if (!linux) execFileSync('xcrun', ['clang', '-O2', here('./macos-resource-stat.c'), '-o', stat]);
const run = promisify(execFile);
const wrap = process.env.SOAK_WRAP ? process.env.SOAK_WRAP.split(' ') : [];
const counters = async pid => {
  if (!linux) return JSON.parse((await run(stat, [String(pid)])).stdout)[0];
  let target = pid;
  if (wrap.length) {
    // The profiler's child is the engine.
    const kids = (await run('pgrep', ['-P', String(pid)]).catch(() => ({ stdout: '' }))).stdout.trim().split('\n');
    if (kids[0]) target = Number(kids.at(-1));
  }
  const status = readFileSync(`/proc/${target}/status`, 'utf8');
  const kib = key => Number(status.match(new RegExp(`${key}:\\s+(\\d+)`))?.[1] ?? 0);
  const [user, system] = readFileSync(`/proc/${target}/stat`, 'utf8').split(') ')[1].split(' ').slice(11, 13).map(Number);
  return { footprintMiB: (kib('RssAnon') + kib('VmSwap')) / 1024, rssMiB: kib('VmRSS') / 1024, cpuSeconds: (user + system) / 100 };
};

const server = createServer();
await new Promise(r => server.listen(0, '127.0.0.1', r));
const port = server.address().port;
await new Promise(r => server.close(r));
const dataDir = `${output}/data`, cwd = `${output}/project`;
mkdirSync(dataDir);
mkdirSync(cwd);
execFileSync('git', ['init', '-q', cwd]);
const env = { ...process.env, HALTERIO_IPC_PORT: String(port), HALTERIO_DATA_DIR: dataDir,
  HALTERIO_HARNESS: 'claude-code', RUST_LOG: process.env.RUST_LOG ?? 'warn',
  HALTERIO_DISABLE_NOTIFICATIONS: '1', HALTERIO_DISABLE_SOUND: '1', HALTERIO_AUTO_UPDATE: '0',
  CLAUDE_CODE_EXECUTABLE: here('./replay-claude.py'),
  HALTERIO_REPLAY_JOURNAL: here('./fixtures/resource-stream.jsonl') };
for (const key of ['HALTERIO_EDGE_TOKEN', 'HALTERIO_ORG_ID']) delete env[key];
const command = [...wrap, bin, ...(headless ? ['headless'] : [])];
const engine = spawn(command[0], command.slice(1), { env, detached: true, stdio: ['ignore', 'ignore', 'pipe'] });
const log = [];
engine.stderr.on('data', d => log.push(d.toString()));
let ws, id = 0;
const pending = new Map(), outcomes = new Map();
try {
  for (let attempt = 0; attempt < 240 && ws?.readyState !== WebSocket.OPEN; attempt++) {
    if (engine.exitCode != null) throw Error('The engine exited; see engine.log');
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
    if ('item' in frame) request?.item?.(frame.item);
  };
  const call = (method, params) => new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(Error(`${method} timed out`)), 30000);
    pending.set(++id, { resolve: v => { clearTimeout(timer); resolve(v); }, reject: e => { clearTimeout(timer); reject(e); } });
    ws.send(JSON.stringify({ id, method, params }));
  });
  await call('EngineReady', {});
  const { deviceId } = await call('LocalDevice', {});
  const spaceId = randomUUID();
  await call('Mutate', { op: 'createSpace', spaceId, deviceId, path: cwd });
  // The sidebar perf-budget measures with.
  for (let index = 0; index < 49; index++) {
    const other = randomUUID();
    await call('Mutate', { op: 'createChat', chatId: other, spaceId });
    await call('Mutate', { op: 'renameChat', chatId: other, title: `Earlier conversation ${index + 1}` });
  }
  pending.set(++id, { reject: () => {}, item: list => {
    for (const session of Array.isArray(list) ? list : Object.values(list ?? {})) {
      if (session?.chatId && session.lastTurnOutcome) outcomes.set(session.chatId, session.lastTurnOutcome);
    }
  } });
  ws.send(JSON.stringify({ id, method: 'WatchSessions', params: {} }));
  await sleep(3000);
  const rows = [];
  const sample = async index => {
    const c = await counters(engine.pid);
    const row = { run: index, at: Date.now(), footprintMiB: +c.footprintMiB.toFixed(2),
      rssMiB: +c.rssMiB.toFixed(2), cpuSeconds: +c.cpuSeconds.toFixed(2) };
    rows.push(row);
    appendFileSync(`${output}/runs.jsonl`, `${JSON.stringify(row)}\n`);
    console.error(JSON.stringify(row));
  };
  await sample(0);
  let failures = 0;
  for (let index = 1; index <= runs; index++) {
    const chat = randomUUID();
    await call('Mutate', { op: 'createChat', chatId: chat, spaceId,
      config: { harness: 'claude-code', model: 'claude-haiku-4-5', reasoning: null, sandbox: 'workspace-write' } });
    await call('Mutate', { op: 'renameChat', chatId: chat, title: `Soak ${index}` });
    await call('QueueCommand', { chatId: chat, command: { kind: 'run', messageId: randomUUID(), request: {
      prompt: 'Replay', model: 'haiku', reasoning: null, modelOptions: {}, cwd,
      sandbox: 'workspace-write', autoApprove: true, resume: null } } });
    const deadline = Date.now() + 240000;
    while (!outcomes.has(chat) && Date.now() < deadline) {
      if (engine.exitCode != null) throw Error('The engine exited; see engine.log');
      await sleep(250);
    }
    if (outcomes.get(chat)?.status !== 'completed') failures++;
    await sleep(2000);
    await call('Mutate', { op: 'deleteChat', chatId: chat });
    outcomes.delete(chat);
    await sleep(Number(process.env.SOAK_SETTLE_MS ?? 3000));
    await sample(index);
  }
  const fit = rows.filter(r => r.run >= 3);
  const mean = f => fit.reduce((sum, r) => sum + f(r), 0) / fit.length;
  const mx = mean(r => r.run), my = mean(r => r.footprintMiB);
  const slope = mean(r => (r.run - mx) * (r.footprintMiB - my)) / mean(r => (r.run - mx) ** 2);
  const summary = { binary: basename(binArg), runs, failures, first: rows[0], last: rows.at(-1),
    slopeMiBPerRun: +slope.toFixed(3) };
  writeFileSync(`${output}/summary.json`, JSON.stringify(summary, null, 2));
  console.log(JSON.stringify(summary));
} finally {
  ws?.close();
  if (process.env.SOAK_KILL === '1') {
    // Only the engine: a profiler wrapping it must live on to write its file.
    let target = engine.pid;
    if (wrap.length) {
      try { target = Number(execFileSync('pgrep', ['-P', String(engine.pid)]).toString().trim().split('\n').at(-1)); }
      catch { /* exited */ }
    }
    try { process.kill(target, 'SIGKILL'); } catch { /* exited */ }
    for (let i = 0; i < 240 && engine.exitCode == null; i++) await sleep(500);
  }
  try { process.kill(-engine.pid, 'SIGTERM'); } catch { /* exited */ }
  await sleep(1500);
  try { process.kill(-engine.pid, 'SIGKILL'); } catch { /* exited */ }
  writeFileSync(`${output}/engine.log`, log.join(''));
}
