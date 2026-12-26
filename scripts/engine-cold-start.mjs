#!/usr/bin/env node
// The engine's part of a cold start, without the app: start the background
// engine (`halterio-engine`, as the app does) on an existing data directory
// and time when it serves its port, when it is ready (EngineReady: assembly
// done, data calls answered) and when the first WatchSessions item arrives.
// The app's chat can paint only after the engine is ready.
// Usage: node scripts/engine-cold-start.mjs HALTERIO_ENGINE DATA_DIR [RUNS=8] [OUTPUT_DIR]
// DATA_DIR is used as it is (copy one, e.g. an engine-soak.mjs run's `data`).
// One run warms the OS caches first; prints the medians of the rest. With
// OUTPUT_DIR, each run's engine log (stdout and stderr) is kept there.
// RUST_LOG passes through (default: the engine's info, Loro quiet).
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { connect, createServer } from 'node:net';
import { fileURLToPath } from 'node:url';

const here = p => fileURLToPath(new URL(p, import.meta.url));
const [binArg, dataArg, runsArg, outArg] = process.argv.slice(2);
if (!binArg || !dataArg) throw Error('Usage: engine-cold-start.mjs HALTERIO_ENGINE DATA_DIR [RUNS] [OUTPUT_DIR]');
const bin = resolve(binArg), dataDir = resolve(dataArg);
if (!existsSync(dataDir)) throw Error(`No data directory at ${dataDir}`);
const runs = Number(runsArg ?? 8);
const output = outArg ? resolve(outArg) : null;
if (output) mkdirSync(output, { recursive: true });

const freePort = async () => {
  const server = createServer();
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  const { port } = server.address();
  await new Promise(r => server.close(r));
  return port;
};
const listening = port => new Promise(r => {
  const socket = connect(port, '127.0.0.1');
  socket.once('connect', () => { socket.destroy(); r(true); });
  socket.once('error', () => r(false));
});

const rows = [];
for (let index = 0; index <= runs; index++) {
  const port = await freePort();
  const env = { ...process.env, HALTERIO_IPC_PORT: String(port), HALTERIO_DATA_DIR: dataDir,
    HALTERIO_MANAGED_ENGINE: '1', RUST_LOG: process.env.RUST_LOG ?? 'info,loro_internal=warn,loro=warn',
    HALTERIO_HARNESS: 'claude-code', HALTERIO_DISABLE_NOTIFICATIONS: '1', HALTERIO_DISABLE_SOUND: '1',
    HALTERIO_AUTO_UPDATE: '0', CLAUDE_CODE_EXECUTABLE: here('./replay-claude.py'),
    HALTERIO_REPLAY_JOURNAL: here('./fixtures/resource-stream.jsonl') };
  for (const key of ['HALTERIO_EDGE_TOKEN', 'HALTERIO_ORG_ID']) delete env[key];
  const started = performance.now();
  const since = () => Math.round(performance.now() - started);
  const engine = spawn(bin, [], { env, stdio: ['ignore', 'pipe', 'pipe'] });
  const log = [];
  for (const stream of [engine.stdout, engine.stderr]) stream.on('data', d => log.push(`[+${since()} ms] ${d}`));
  let portMs;
  for (;;) {
    if (engine.exitCode != null) throw Error(`The engine exited:\n${log.join('')}`);
    if (await listening(port)) { portMs = since(); break; }
    if (since() > 30000) throw Error('The engine never listened');
    await sleep(5);
  }
  const token = readFileSync(`${dataDir}/ipc/ipc-token`, 'utf8').trim();
  const ws = new WebSocket(`ws://127.0.0.1:${port}`, { headers: { authorization: `Bearer ${token}` } });
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
  const pending = new Map();
  let id = 0;
  ws.onmessage = event => {
    const frame = JSON.parse(event.data);
    const request = pending.get(frame.id);
    if (!request) return;
    if ('err' in frame) request.reject(Error(JSON.stringify(frame.err)));
    else if ('ok' in frame || 'item' in frame) request.resolve(frame.ok ?? frame.item);
  };
  const call = (method, params) => new Promise((resolve, reject) => {
    pending.set(++id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });
  await call('EngineInfo', {});
  const infoMs = since();
  await call('EngineReady', {});
  const readyMs = since();
  await call('WatchSessions', {});
  const sessionsMs = since();
  ws.close();
  engine.kill('SIGTERM');
  await new Promise(r => engine.once('exit', r));
  const row = { run: index, portMs, infoMs, readyMs, sessionsMs };
  console.error(JSON.stringify(row));
  if (output) writeFileSync(`${output}/run-${index}.log`, log.join(''));
  if (index > 0) rows.push(row);
  await sleep(1000);
}
const median = key => rows.map(r => r[key]).sort((a, b) => a - b)[Math.floor(rows.length / 2)];
console.log(JSON.stringify({ medians: { portMs: median('portMs'), readyMs: median('readyMs'),
  sessionsMs: median('sessionsMs') }, rows }));
