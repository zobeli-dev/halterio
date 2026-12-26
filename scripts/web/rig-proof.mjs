#!/usr/bin/env node
// End-to-end proof against a running rig (scripts/web/dev-rig.sh start), doing
// what the browser app will do, as the dev user:
//   (a) registry socket: hello, print the devices / spaces / chats rows;
//   (b) device relay as role=client to rig engine A: EngineInfo, WatchChats
//       (first item), ListHarnesses, ListModels, Mutate createChat,
//       WatchDocMessages + QueueCommand run on the mock harness, printing the
//       transcript stream until the assistant turn is complete;
//   (c) registry again: the new chat row and its session row arrived as
//       `rows` frames on the socket opened in (a).
// Usage: node scripts/web/rig-proof.mjs [rig.json] (or HALTERIO_RIG_MANIFEST)
// Env:   RIG_PROOF_ENGINE=rig-b picks the other engine; RIG_PROOF_VERBOSE=1
//        prints every transcript item in full.
//        RIG_PROOF_PROMPT overrides the prompt (the mock harness scripts
//        `/error <message>` and `/fanout N`).
import { loadManifest, registrySocket, relayClient, sleep } from './rig-lib.mjs';

const manifest = loadManifest();
const engine = manifest.engines.find(e => e.name === (process.env.RIG_PROOF_ENGINE ?? 'rig-a'));
if (!engine?.deviceId) throw Error('the rig manifest has no seeded engine; run dev-rig.sh start');
const verbose = process.env.RIG_PROOF_VERBOSE === '1';
const short = (value, max = 400) => {
  const text = JSON.stringify(value);
  return text.length > max ? `${text.slice(0, max)}… (${text.length} chars)` : text;
};
const step = title => console.log(`\n== ${title}`);
const started = Date.now();

// ── (a) registry ───────────────────────────────────────────────────────────
step('registry socket');
const webDevice = `web-proof-${crypto.randomUUID().slice(0, 8)}`;
const liveRows = [];
const registry = await registrySocket({
  ...manifest, device: webDevice,
  onFrame: frame => { if (frame.t === 'rows') liveRows.push(...frame.rows); },
});
console.log(`url      ${registry.url}`);
const { state } = registry;
const byKind = {};
for (const row of state.rows) (byKind[row.kind] ??= []).push(row);
console.log(`state    seq=${state.seq} full=${state.full} gcFloor=${state.gcFloor} rows=${state.rows.length}`
  + ` kinds=${short(Object.fromEntries(Object.entries(byKind).map(([k, v]) => [k, v.length])))}`);
console.log(`presence ${short(state.presence)}`);
for (const kind of ['devices', 'spaces', 'chats', 'sessions']) {
  for (const row of byKind[kind] ?? []) {
    console.log(`${kind.padEnd(8)} id=${row.id} seq=${row.seq} deleted=${row.deleted} fields=${short(row.fields, 600)}`);
  }
}
if (state.rows[0]) console.log(`raw row  ${short(state.rows[0], 1200)}`);

// ── (b) relay ──────────────────────────────────────────────────────────────
step(`device relay as role=client -> ${engine.name} (${engine.deviceId})`);
const relay = await relayClient({ ...manifest, deviceId: engine.deviceId });
console.log(`url      ${relay.url}`);

const info = await relay.call('EngineInfo');
console.log(`EngineInfo    ${short(info, 900)}`);
if (info.deviceId !== engine.deviceId) throw Error('the relay reached another device');

const chats = await relay.call('WatchChats');
console.log(`WatchChats    first item: ${chats.length} chats${chats[0] ? `; [0]=${short(chats[0], 700)}` : ''}`);

const harnesses = await relay.call('ListHarnesses');
console.log(`ListHarnesses ${harnesses.length} harnesses: ${short(harnesses.map(h => h.id ?? h.harness ?? h), 300)}`);
const mock = harnesses.find(h => (h.id ?? h.harness) === 'mock');
console.log(`  mock        ${short(mock, 900)}`);

const models = await relay.call('ListModels', { harness: 'mock' });
console.log(`ListModels    mock: ${short(models, 500)}`);

const chatId = crypto.randomUUID();
const createChat = {
  op: 'createChat', chatId, spaceId: engine.spaceId,
  config: { harness: 'mock', model: null, reasoning: null, sandbox: 'workspace-write' },
};
console.log(`Mutate        -> ${short(createChat)}`);
console.log(`Mutate        <- ${short(await relay.call('Mutate', createChat))}`);

// Materialize the transcript the way a client must: reset replaces, upsert
// inserts or replaces by entry id, append extends one text part, remove drops.
const transcript = [];
let items = 0, turnDone;
const done = new Promise(resolve => { turnDone = resolve; });
const apply = item => {
  items++;
  if (item.reset) transcript.splice(0, transcript.length, ...item.reset);
  for (const { after, entry } of item.upsert ?? []) {
    const at = transcript.findIndex(e => e.id === entry.id);
    if (at >= 0) transcript[at] = entry;
    else transcript.splice(after == null ? 0 : transcript.findIndex(e => e.id === after) + 1, 0, entry);
  }
  for (const { entry, part, text } of item.append ?? []) {
    const target = transcript.find(e => e.id === entry)?.parts.find(p => p.id === part);
    if (target) target.text += text;
  }
  for (const id of item.remove ?? []) {
    const at = transcript.findIndex(e => e.id === id);
    if (at >= 0) transcript.splice(at, 1);
  }
  const keys = Object.keys(item).join(',');
  const summary = item.reset ? `reset entries=${item.reset.length}`
    : `upsert=${(item.upsert ?? []).map(u => `${u.entry.role}:${u.entry.status ?? '-'}:${u.entry.parts.map(p => p.kind).join('+')}`).join(' ')}`
      + ` append=${(item.append ?? []).map(a => JSON.stringify(a.text.slice(0, 40))).join(' ')}`
      + ` remove=${(item.remove ?? []).length} count=${item.count}`;
  console.log(`  item ${String(items).padStart(2)} +${Date.now() - runAt} ms [${keys}] ${summary}`);
  if (verbose || items <= 4) console.log(`          ${short(item, verbose ? 100000 : 900)}`);
  if (item.count != null && item.count !== transcript.length) console.log(`  !! count ${item.count} != ${transcript.length} materialized`);
  const assistant = transcript.findLast(e => e.role === 'assistant');
  if (assistant?.status === 'complete' && transcript.some(e => e.role === 'user')) turnDone();
};
let runAt = Date.now();
const watch = relay.stream('WatchDocMessages', { chatId, openingTail: true }, apply);
watch.finished.catch(error => { console.log(`WatchDocMessages failed: ${error.message}`); turnDone(); });

const messageId = crypto.randomUUID();
const queue = {
  chatId,
  command: {
    kind: 'run', messageId,
    request: {
      prompt: process.env.RIG_PROOF_PROMPT ?? 'web rig proof: report in', harness: 'mock', model: null, reasoning: null,
      cwd: engine.project, sandbox: 'workspace-write', autoApprove: true, resume: null,
    },
  },
};
runAt = Date.now();
console.log(`QueueCommand  -> ${short(queue, 700)}`);
const queued = await relay.call('QueueCommand', queue);
console.log(`QueueCommand  <- ${short(queued)}`);
console.log('WatchDocMessages stream:');
await Promise.race([done, sleep(30000).then(() => { throw Error('the turn did not complete in 30 s'); })]);
const turnMs = Date.now() - runAt;
watch.cancel();

console.log(`turn complete in ${turnMs} ms, ${items} stream items, ${transcript.length} entries:`);
for (const entry of transcript) {
  console.log(`  ${entry.role.padEnd(9)} ${entry.status ?? '-'} device=${entry.deviceId} id=${entry.id}`);
  for (const part of entry.parts) {
    console.log(`    ${part.kind.padEnd(9)} ${short(part.kind === 'tool' ? { call: part.call, resolved: part.resolved, isError: part.isError, output: part.output } : part.text ?? part, 240)}`);
  }
}
const status = await relay.call('GetCommandStatus', { chatId, commandId: queued.commandId });
console.log(`GetCommandStatus ${short(status)}`);
const sessions = await relay.call('WatchSessions');
console.log(`WatchSessions    ${short(sessions.find(s => s.chatId === chatId), 600)}`);

// ── (c) registry saw it ────────────────────────────────────────────────────
step('registry rows pushed to the socket during the run');
for (let waited = 0; waited < 5000; waited += 100) {
  if (liveRows.some(r => r.kind === 'sessions' && r.id.includes(chatId) && r.fields?.status === 'idle')) break;
  await sleep(100);
}
for (const row of liveRows.filter(r => r.id.includes(chatId))) {
  console.log(`${row.kind.padEnd(8)} id=${row.id} seq=${row.seq} fields=${short(row.fields, 700)}`);
}
const chatRow = liveRows.findLast(r => r.kind === 'chats' && r.id === chatId);
if (!chatRow) throw Error('the registry socket never delivered the new chat row');

relay.close();
registry.close();
console.log(`\nPASS in ${Date.now() - started} ms (chat ${chatId} on ${engine.name})`);
process.exit(0);
