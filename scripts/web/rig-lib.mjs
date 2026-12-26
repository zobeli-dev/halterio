// Shared plumbing for the web rig scripts (plain Node >= 22 or Bun, no deps):
// the engine RPC envelope over three transports. The browser app uses the
// same envelope over the same relay socket, so `relayClient` doubles as a
// reference implementation.
//
//   envelope  client -> engine  {id, method, params}   |  {id, cancel: true}
//             engine -> client  {id, ok} | {id, err} | {id, item}... {id, done: true}
//   ipc       ws://127.0.0.1:<ipcPort>, header Authorization: Bearer <dataDir/ipc/ipc-token>,
//             one envelope per text message
//   relay     <edge>/device/<deviceId>/ws?role=client&connId=<uuid>&token=<bearer>,
//             binary frames: uleb128(headerLen) | JSON {s, k} | payload,
//             s = k = "rpc" and the payload is one envelope as UTF-8 JSON
import { readFileSync } from 'node:fs';

export const manifestPath = () =>
  process.argv[2] ?? process.env.HALTERIO_RIG_MANIFEST ?? `${process.env.HALTERIO_RIG_DIR ?? ''}/rig.json`;
export const loadManifest = (path = manifestPath()) => JSON.parse(readFileSync(path, 'utf8'));

const encoder = new TextEncoder();
const decoder = new TextDecoder();

export const encodeDeviceFrame = (header, payload) => {
  const head = encoder.encode(JSON.stringify(header));
  const len = [];
  let n = head.length;
  do {
    let byte = n & 0x7f;
    n >>>= 7;
    if (n !== 0) byte |= 0x80;
    len.push(byte);
  } while (n !== 0);
  const out = new Uint8Array(len.length + head.length + payload.length);
  out.set(len, 0);
  out.set(head, len.length);
  out.set(payload, len.length + head.length);
  return out;
};

export const decodeDeviceFrame = bytes => {
  let offset = 0, len = 0, shift = 0;
  for (;;) {
    const byte = bytes[offset++];
    len |= (byte & 0x7f) << shift;
    if ((byte & 0x80) === 0) break;
    shift += 7;
  }
  const header = JSON.parse(decoder.decode(bytes.subarray(offset, offset + len)));
  return { header, payload: bytes.subarray(offset + len) };
};

const opened = (ws, what) => new Promise((resolve, reject) => {
  ws.addEventListener('open', () => resolve(ws), { once: true });
  ws.addEventListener('error', event => reject(Error(`${what}: ${event.message ?? 'socket error'}`)), { once: true });
  ws.addEventListener('close', event => reject(Error(`${what}: closed ${event.code} ${event.reason}`)), { once: true });
});

// The envelope's client half over any "send one JSON text" function.
const envelope = send => {
  const pending = new Map();
  let nextId = 0;
  const fail = error => {
    for (const request of pending.values()) request.fail(error);
    pending.clear();
  };
  const receive = frame => {
    const request = pending.get(frame.id);
    if (!request) return;
    if ('err' in frame && frame.err != null) { pending.delete(frame.id); request.fail(Error(frame.err)); }
    else if ('item' in frame) request.item(frame.item);
    else if (frame.done) { pending.delete(frame.id); request.done(); }
    else if ('ok' in frame) { pending.delete(frame.id); request.ok(frame.ok); }
  };
  // Unary call: resolves with `ok`. A stream method called this way resolves
  // with its first item and is then cancelled.
  const call = (method, params = {}, timeoutMs = 20000) => new Promise((resolve, reject) => {
    const id = ++nextId;
    const timer = setTimeout(() => { pending.delete(id); reject(Error(`${method}: no reply in ${timeoutMs} ms`)); }, timeoutMs);
    const settle = fn => value => { clearTimeout(timer); fn(value); };
    pending.set(id, {
      ok: settle(resolve),
      fail: settle(error => reject(Error(`${method}: ${error.message}`))),
      item: settle(value => { pending.delete(id); send({ id, cancel: true }); resolve(value); }),
      done: settle(() => resolve(undefined)),
    });
    send({ id, method, params });
  });
  // Stream call: onItem per item; the returned promise settles on done/err.
  // `cancel()` on the returned handle stops it.
  const stream = (method, params, onItem) => {
    const id = ++nextId;
    let finish;
    const finished = new Promise((resolve, reject) => {
      finish = resolve;
      pending.set(id, {
        ok: resolve, done: resolve, item: onItem,
        fail: error => reject(Error(`${method}: ${error.message}`)),
      });
    });
    send({ id, method, params });
    return { id, finished, cancel: () => { pending.delete(id); send({ id, cancel: true }); finish(); } };
  };
  return { call, stream, receive, fail };
};

// Local IPC client of one rig engine (used to seed and to compare).
export const ipcClient = async engine => {
  const token = readFileSync(`${engine.dataDir}/ipc/ipc-token`, 'utf8').trim();
  const ws = new WebSocket(`ws://127.0.0.1:${engine.ipcPort}`, { headers: { authorization: `Bearer ${token}` } });
  await opened(ws, `ipc :${engine.ipcPort}`);
  const rpc = envelope(frame => ws.send(JSON.stringify(frame)));
  ws.addEventListener('message', event => rpc.receive(JSON.parse(event.data)));
  ws.addEventListener('close', () => rpc.fail(Error('ipc socket closed')));
  return { ...rpc, close: () => ws.close() };
};

// Account relay client: what the browser does. `onRelay` sees the relay's own
// control frames (k = " relay", payload {"error": "host_offline" | ...}).
export const relayClient = async ({ edgeWsUrl, token, deviceId, connId = crypto.randomUUID(), onRelay }) => {
  const url = `${edgeWsUrl}/device/${deviceId}/ws?role=client&connId=${connId}&token=${encodeURIComponent(token)}`;
  const ws = new WebSocket(url);
  ws.binaryType = 'arraybuffer';
  await opened(ws, `relay ${deviceId}`);
  const rpc = envelope(frame =>
    ws.send(encodeDeviceFrame({ s: 'rpc', k: 'rpc' }, encoder.encode(JSON.stringify(frame)))));
  ws.addEventListener('message', event => {
    if (typeof event.data === 'string') return; // "pong"
    const { header, payload } = decodeDeviceFrame(new Uint8Array(event.data));
    if (header.k === 'rpc') {
      // The host writes ndjson: one frame may carry several envelope lines.
      for (const line of decoder.decode(payload).split('\n')) if (line.trim()) rpc.receive(JSON.parse(line));
    } else if (header.k === ' relay') {
      const control = JSON.parse(decoder.decode(payload));
      onRelay?.(control);
      rpc.fail(Error(`relay: ${control.error}`));
    }
  });
  ws.addEventListener('close', event => rpc.fail(Error(`relay socket closed ${event.code} ${event.reason}`)));
  const ping = setInterval(() => ws.readyState === 1 && ws.send('ping'), 10000);
  return { ...rpc, connId, url, close: () => { clearInterval(ping); ws.close(); } };
};

// Registry room socket: JSON text frames. Resolves once the first `state`
// frame arrived; `onFrame` then sees every later frame.
export const registrySocket = async ({ edgeWsUrl, token, orgId, device, cursor = null, onFrame }) => {
  const url = `${edgeWsUrl}/registry/${orgId}/ws?device=${device}&token=${encodeURIComponent(token)}`;
  const ws = new WebSocket(url);
  await opened(ws, 'registry');
  const state = await new Promise((resolve, reject) => {
    let ready = false;
    ws.addEventListener('message', event => {
      const frame = JSON.parse(event.data);
      if (frame.t === 'state' && !ready) { ready = true; resolve(frame); }
      else if (frame.t === 'error' && !ready) reject(Error(`registry: ${frame.code} ${frame.message}`));
      else onFrame?.(frame);
    });
    ws.addEventListener('close', event => reject(Error(`registry closed ${event.code} ${event.reason}`)));
    ws.send(JSON.stringify({ t: 'hello', cursor, device }));
  });
  return { state, url, send: frame => ws.send(JSON.stringify(frame)), close: () => ws.close() };
};

export const edgeJson = async (manifest, path, init = {}) => {
  const response = await fetch(`${manifest.edgeUrl}${path}`, {
    ...init, headers: { authorization: `Bearer ${manifest.token}`, ...(init.headers ?? {}) },
  });
  const text = await response.text();
  let body;
  try { body = JSON.parse(text); } catch { body = text; }
  return { status: response.status, body };
};

export const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
