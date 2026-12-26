#!/usr/bin/env node
// A data directory with many sessions that have messages, for measuring the
// engine on a populated profile (cold start, idle memory, the message index
// backfill; docs/design/message-search.md). Starts BIN on OUTPUT_DIR/data,
// makes COUNT sessions in one project and streams the bundled replay into
// each (no API calls, no delay between deltas), CONCURRENCY at a time, then
// stops the engine. Each session's prompt names a few words of its own, so
// searches can tell them apart.
// Usage: node scripts/engine-seed-sessions.mjs BIN OUTPUT_DIR [COUNT=300] [CONCURRENCY=6]
// BIN is a `halterio-engine` (or `halterio`, run as `halterio headless`).
// Use OUTPUT_DIR/data with engine-cold-start.mjs (copy it first).
import { spawn, execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, existsSync } from 'node:fs';
import { basename, resolve } from 'node:path';
import { randomUUID } from 'node:crypto';
import { setTimeout as sleep } from 'node:timers/promises';
import { createServer } from 'node:net';
import { fileURLToPath } from 'node:url';

const here = p => fileURLToPath(new URL(p, import.meta.url));
const [binArg, outArg, countArg, concurrencyArg] = process.argv.slice(2);
if (!binArg || !outArg) throw Error('Usage: engine-seed-sessions.mjs BIN OUTPUT_DIR [COUNT] [CONCURRENCY]');
const output = resolve(outArg);
if (existsSync(output)) throw Error('Use a new output directory');
const count = Number(countArg ?? 300), concurrency = Number(concurrencyArg ?? 6);
const dataDir = `${output}/data`, cwd = `${output}/project`;
mkdirSync(dataDir, { recursive: true });
mkdirSync(cwd);
execFileSync('git', ['init', '-q', cwd]);

const server = createServer();
await new Promise(r => server.listen(0, '127.0.0.1', r));
const port = server.address().port;
await new Promise(r => server.close(r));
const env = { ...process.env, HALTERIO_IPC_PORT: String(port), HALTERIO_DATA_DIR: dataDir,
  HALTERIO_HARNESS: 'claude-code', RUST_LOG: process.env.RUST_LOG ?? 'warn',
  HALTERIO_DISABLE_NOTIFICATIONS: '1', HALTERIO_DISABLE_SOUND: '1', HALTERIO_AUTO_UPDATE: '0',
  CLAUDE_CODE_EXECUTABLE: here('./replay-claude.py'), HALTERIO_REPLAY_DELAY_MS: '0',
  HALTERIO_REPLAY_JOURNAL: here('./fixtures/resource-stream.jsonl') };
for (const key of ['HALTERIO_EDGE_TOKEN', 'HALTERIO_ORG_ID']) delete env[key];
const bin = resolve(binArg);
const args = basename(bin) === 'halterio' ? ['headless'] : [];
const engine = spawn(bin, args, { env, detached: true, stdio: ['ignore', 'ignore', 'inherit'] });

const words = ('amber basil cedar delta ember fjord garnet harbor indigo juniper kelp lagoon ' +
  'meadow nectar orchid pepper quartz raven saffron tundra umber violet walnut xenon yarrow ' +
  'zephyr anchor beacon canyon dune estuary falcon glacier heron island jasper kestrel lantern').split(' ');
const pick = (i, k) => words[(i * 7 + k * 13) % words.length];

let ws, id = 0;
const pending = new Map(), outcomes = new Map();
try {
  for (let attempt = 0; attempt < 240 && ws?.readyState !== WebSocket.OPEN; attempt++) {
    if (engine.exitCode != null) throw Error('The engine exited');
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
    const timer = setTimeout(() => reject(Error(`${method} timed out`)), 60000);
    pending.set(++id, { resolve: v => { clearTimeout(timer); resolve(v); }, reject: e => { clearTimeout(timer); reject(e); } });
    ws.send(JSON.stringify({ id, method, params }));
  });
  await call('EngineReady', {});
  const { deviceId } = await call('LocalDevice', {});
  const spaceId = randomUUID();
  await call('Mutate', { op: 'createSpace', spaceId, deviceId, path: cwd });
  pending.set(++id, { reject: () => {}, item: list => {
    for (const session of Array.isArray(list) ? list : Object.values(list ?? {})) {
      if (session?.chatId && session.lastTurnOutcome) outcomes.set(session.chatId, session.lastTurnOutcome);
    }
  } });
  ws.send(JSON.stringify({ id, method: 'WatchSessions', params: {} }));
  const started = Date.now();
  let failures = 0, next = 0;
  const one = async index => {
    const chat = randomUUID();
    await call('Mutate', { op: 'createChat', chatId: chat, spaceId,
      config: { harness: 'claude-code', model: 'claude-haiku-4-5', reasoning: null, sandbox: 'workspace-write' } });
    await call('Mutate', { op: 'renameChat', chatId: chat, title: `Seeded session ${index + 1}` });
    const prompt = `Session ${index + 1}: look at the ${pick(index, 1)} ${pick(index, 2)} and the ${pick(index, 3)} module`;
    await call('QueueCommand', { chatId: chat, command: { kind: 'run', messageId: randomUUID(), request: {
      prompt, model: 'haiku', reasoning: null, modelOptions: {}, cwd,
      sandbox: 'workspace-write', autoApprove: true, resume: null } } });
    const deadline = Date.now() + 240000;
    while (!outcomes.has(chat) && Date.now() < deadline) {
      if (engine.exitCode != null) throw Error('The engine exited');
      await sleep(100);
    }
    if (outcomes.get(chat)?.status !== 'completed') failures++;
  };
  await Promise.all(Array.from({ length: concurrency }, async () => {
    while (next < count) await one(next++);
  }));
  // The last snapshots land within the 1 s flush.
  await sleep(3000);
  console.log(JSON.stringify({ sessions: count, failures, seconds: Math.round((Date.now() - started) / 1000), dataDir }));
} finally {
  ws?.close();
  try { process.kill(-engine.pid, 'SIGTERM'); } catch { /* exited */ }
  for (let i = 0; i < 40 && engine.exitCode == null; i++) await sleep(250);
  try { process.kill(-engine.pid, 'SIGKILL'); } catch { /* exited */ }
}
