// Plays the person at a Halterio host for scripts/ios/live-smoke.sh: over the
// engine's local IPC it enables the mock harness and loopback remote access,
// opens a pairing offer (printed as `OFFER <uri>`), and approves the first
// request with the scopes the host suggests, plus any in HALTERIO_LIVE_SCOPES
// (comma separated; `workspace` for LiveProjectTests).
//
//   node live-host.cjs <ipc-port> <ipc-token> <remote-port> [projects]
const WebSocket = require(process.env.WS_PATH || 'ws');
const [port, token, remotePort, projects] = process.argv.slice(2);
const ws = new WebSocket(`ws://127.0.0.1:${port}`, { headers: { Authorization: `Bearer ${token}` } });
let next = 1;
const pending = new Map();
const streams = new Map();
const call = (method, params = {}) => new Promise((resolve, reject) => {
  const id = next++;
  pending.set(id, { resolve, reject });
  ws.send(JSON.stringify({ id, method, params }));
});
const watch = (method, params, onItem) => {
  const id = next++;
  streams.set(id, onItem);
  ws.send(JSON.stringify({ id, method, params }));
};
ws.on('message', (raw) => {
  const frame = JSON.parse(raw.toString());
  if (streams.has(frame.id) && 'item' in frame) return streams.get(frame.id)(frame.item);
  const p = pending.get(frame.id);
  if (!p) return;
  pending.delete(frame.id);
  frame.err ? p.reject(new Error(frame.err)) : p.resolve(frame.ok);
});
ws.on('open', async () => {
  try {
    // The mock harness can't be toggled in Settings; start the host with
    // HALTERIO_HARNESS=mock (as scripts/remote-smoke.sh does).
    await call('SetHarnessEnabled', { harness: 'mock', enabled: true }).catch(() => {});
    const status = await call('SetRemoteAccess', { enabled: true, bind: '127.0.0.1', port: Number(remotePort) });
    if (!status.listening) throw new Error(`not listening: ${JSON.stringify(status)}`);
    const extra = (process.env.HALTERIO_LIVE_SCOPES || '').split(',').map((s) => s.trim()).filter(Boolean);
    if (projects && extra.includes('workspace')) {
      const server = await require('./live-git.cjs')(projects);
      console.log(`ORIGIN git://127.0.0.1:${server.address().port}/origin.git`);
    }
    const offer = await call('BeginPairing', {});
    console.log(`OFFER ${offer.uri}`);
    let approved = false;
    watch('WatchPairingRequests', {}, async (view) => {
      if (approved || !view || !view.pending) return;
      approved = true;
      const request = view.pending;
      const scopes = [...new Set([...request.suggestedScopes, ...extra])];
      const result = await call('ApprovePairing', { requestId: request.requestId, scopes });
      console.log(`APPROVED ${request.name} ${JSON.stringify(result.device?.scopes ?? scopes)}`);
    });
  } catch (err) {
    console.error(`FAIL ${err.message}`);
    process.exit(1);
  }
});
ws.on('error', (err) => { console.error(`FAIL ${err.message}`); process.exit(1); });
