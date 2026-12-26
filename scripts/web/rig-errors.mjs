#!/usr/bin/env node
// Error and edge cases a browser client must handle, recorded against a
// running rig. Prints what the edge and the engine actually answer; exits 0
// unless a probe itself breaks. Engine B is never stopped here: the
// host_offline case uses a device id nobody hosts plus, with
// RIG_ERRORS_OFFLINE_DEVICE=<id>, a claimed device whose engine is down.
// Usage: node scripts/web/rig-errors.mjs [rig.json]
import http from 'node:http';
import { decodeDeviceFrame, encodeDeviceFrame, loadManifest, registrySocket, relayClient, sleep } from './rig-lib.mjs';

const manifest = loadManifest();
const [a] = manifest.engines;
const text = new TextDecoder();
const short = (value, max = 500) => {
  const out = typeof value === 'string' ? value : JSON.stringify(value);
  return out.length > max ? `${out.slice(0, max)}… (${out.length} chars)` : out;
};
const step = title => console.log(`\n== ${title}`);

// The HTTP status of a WebSocket upgrade (browsers hide it: they only see
// close code 1006).
const upgradeStatus = path => new Promise(resolve => {
  const request = http.request(`${manifest.edgeUrl}${path}`, {
    headers: { connection: 'Upgrade', upgrade: 'websocket', 'sec-websocket-version': '13', 'sec-websocket-key': 'dGhlIHNhbXBsZSBub25jZQ==' },
  });
  request.on('upgrade', (response, socket) => { socket.destroy(); resolve('101'); });
  request.on('response', response => {
    let body = '';
    response.on('data', chunk => { body += chunk; });
    response.on('end', () => resolve(`${response.statusCode} ${body}`));
  });
  request.on('error', error => resolve(`error ${error.message}`));
  request.end();
});
const token = encodeURIComponent(manifest.token);

step('upgrade statuses');
for (const [label, path] of [
  ['relay, no token', `/device/${a.deviceId}/ws?role=client`],
  ['relay, own user', `/device/${a.deviceId}/ws?role=client&token=${token}`],
  ['relay, own user without org', `/device/${a.deviceId}/ws?role=client&token=${manifest.userId}`],
  ['relay, another user', `/device/${a.deviceId}/ws?role=client&token=intruder%40${manifest.orgId}`],
  ['relay, device nobody hosts', `/device/${crypto.randomUUID()}/ws?role=client&token=${token}`],
  ['relay, bad device id', `/device/bad.id/ws?role=client&token=${token}`],
  ['registry, no token', `/registry/${manifest.orgId}/ws?device=x`],
  ['registry, own org', `/registry/${manifest.orgId}/ws?device=x&token=${token}`],
  ['registry, token without org', `/registry/${manifest.orgId}/ws?device=x&token=${manifest.userId}`],
  ['registry, another org', `/registry/other-org/ws?device=x&token=${token}`],
]) console.log(`${label.padEnd(30)} ${await upgradeStatus(path)}`);

step('plain HTTP (no upgrade header, CORS)');
for (const [label, path, init] of [
  ['GET /health', '/health', {}],
  ['GET registry ws without upgrade', `/registry/${manifest.orgId}/ws`, { headers: { authorization: `Bearer ${manifest.token}` } }],
  ['GET registry rows', `/registry/${manifest.orgId}/rows?since=0`, { headers: { authorization: `Bearer ${manifest.token}` } }],
  ['GET device status', `/device/${a.deviceId}/status`, { headers: { authorization: `Bearer ${manifest.token}` } }],
  ['OPTIONS preflight', `/registry/${manifest.orgId}/rows`, { method: 'OPTIONS', headers: { origin: 'https://app.halterio.com', 'access-control-request-method': 'GET', 'access-control-request-headers': 'authorization' } }],
]) {
  const response = await fetch(`${manifest.edgeUrl}${path}`, init);
  const body = await response.text();
  console.log(`${label.padEnd(32)} ${response.status} acao=${response.headers.get('access-control-allow-origin')} ${short(body, 200)}`);
}

step('registry frames');
const registry = await registrySocket({ ...manifest, device: 'web-errors', onFrame: frame => console.log(`  <- ${short(frame, 300)}`) });
console.log(`hello with cursor=null -> state seq=${registry.state.seq} full=${registry.state.full} rows=${registry.state.rows.length}`);
registry.send({ t: 'probe' });
registry.send({ t: 'nonsense' });
registry.send({ t: 'presence', at: Date.now() });
await sleep(300);
registry.close();
const delta = await registrySocket({ ...manifest, device: 'web-errors', cursor: registry.state.seq });
console.log(`hello with cursor=${registry.state.seq} -> state seq=${delta.state.seq} full=${delta.state.full} rows=${delta.state.rows.length} presence=${short(delta.state.presence, 300)}`);
delta.close();
{
  const ws = new WebSocket(`${manifest.edgeWsUrl}/registry/${manifest.orgId}/ws?device=web-errors&token=${token}`);
  await new Promise(resolve => ws.addEventListener('open', resolve));
  const closed = new Promise(resolve => ws.addEventListener('close', event => resolve(`${event.code} ${event.reason}`)));
  ws.addEventListener('message', event => console.log(`  <- ${short(event.data, 200)}`));
  ws.send(JSON.stringify({ t: 'push', batch: 'b1', ops: [] }));
  await sleep(200);
  ws.send(new Uint8Array([1, 2, 3]));
  console.log(`push before hello, then a binary frame -> close ${await closed}`);
}

step('relay RPC errors');
const relay = await relayClient({ ...manifest, deviceId: a.deviceId });
const attempt = async (method, params) => {
  try { console.log(`${method.padEnd(22)} ok  ${short(await relay.call(method, params, 8000), 300)}`); }
  catch (error) { console.log(`${method.padEnd(22)} err ${short(error.message, 300)}`); }
};
await attempt('NoSuchMethod', {});
await attempt('Mutate', { op: 'createChat', chatId: crypto.randomUUID(), spaceId: 'no-such-space' });
await attempt('Mutate', { op: 'noSuchOp' });
await attempt('QueueCommand', { chatId: crypto.randomUUID(), command: { kind: 'interrupt' } });
await attempt('GetCommandStatus', { chatId: crypto.randomUUID(), commandId: 'x' });
await attempt('ListModels', { harness: 'not-a-harness' });
// Local-only surfaces refused at the relay boundary (crates/engine/src/lib.rs start_host_relay).
await attempt('RemoteStatus', {});
await attempt('AnswerSecretRequest', { id: 'x', value: 'y' });
// Engine-to-edge surfaces the relay does serve.
await attempt('LocalDevice', {});
await attempt('AuthStatus', {});
await attempt('ListOrgs', {});
await attempt('CloudComputers', {});
await attempt('CloudProviders', {});
await attempt('SyncStatus', {});
await attempt('WatchDevices', {});
await attempt('WatchSpaces', {});
await attempt('WatchSidebarPreferences', {});
await attempt('ListRepos', {});
await attempt('ListBranches', { repoPath: a.project });
await attempt('WatchCheckoutDiffStats', {});

step('stream cancel');
{
  let items = 0;
  const watch = relay.stream('WatchSessions', {}, () => { items++; });
  await sleep(300);
  watch.cancel();
  await watch.finished;
  console.log(`WatchSessions: ${items} item(s) before {id, cancel: true}; no further frames expected`);
}
relay.close();

step('relay control frames');
const raw = (deviceId, connId = crypto.randomUUID()) => new Promise(resolve => {
  const ws = new WebSocket(`${manifest.edgeWsUrl}/device/${deviceId}/ws?role=client&connId=${connId}&token=${token}`);
  ws.binaryType = 'arraybuffer';
  const seen = [];
  ws.addEventListener('message', event => {
    if (typeof event.data === 'string') { seen.push(`text ${event.data}`); return; }
    const { header, payload } = decodeDeviceFrame(new Uint8Array(event.data));
    seen.push(`header=${JSON.stringify(header)} payload=${text.decode(payload)}`);
  });
  ws.addEventListener('open', () => {
    ws.send('ping');
    ws.send(encodeDeviceFrame({ s: 'rpc', k: 'rpc' }, new TextEncoder().encode(JSON.stringify({ id: 1, method: 'EngineInfo', params: {} }))));
    setTimeout(() => { ws.close(); resolve(seen); }, 1500);
  });
  ws.addEventListener('error', () => resolve(['socket error (upgrade refused)']));
});
if (process.env.RIG_ERRORS_OFFLINE_DEVICE) {
  console.log(`claimed device, engine down (${process.env.RIG_ERRORS_OFFLINE_DEVICE}):`);
  for (const line of await raw(process.env.RIG_ERRORS_OFFLINE_DEVICE)) console.log(`  <- ${short(line, 400)}`);
}
console.log('online device, text ping then EngineInfo:');
for (const line of await raw(a.deviceId)) console.log(`  <- ${short(line, 400)}`);
process.exit(0);
