// Test doubles for the protocol layer: a clock driven by hand and a WebSocket that the
// test plays the server side of. Used by the unit tests here and in src/lib/backend/live.

import type { Clock } from "./clock";
import { decodeFrame, decodeText, encodeFrame, encodeText, KIND_DL, KIND_ECHO, KIND_RELAY, KIND_RPC } from "./frame";
import { CONTROL_ECHO, CONTROL_REVOKED, IkResponder, RESUME_PRELUDE, type DhKey, type NoiseSession } from "./noise";
import type { SocketLike } from "./relay-link";
import { nobleEphemeral } from "./device-key.fixed";

export class FakeClock implements Clock {
  private time: number;
  private seq = 0;
  private timers = new Map<number, { at: number; fn: () => void; order: number }>();

  constructor(start = 1_800_000_000_000) {
    this.time = start;
  }

  now(): number {
    return this.time;
  }

  setTimeout(fn: () => void, ms: number): unknown {
    const id = ++this.seq;
    this.timers.set(id, { at: this.time + Math.max(0, ms), fn, order: id });
    return id;
  }

  clearTimeout(handle: unknown): void {
    this.timers.delete(handle as number);
  }

  get pendingTimers(): number {
    return this.timers.size;
  }

  /** Move time forward, running every timer that comes due, in order, letting promises settle between them. */
  async advance(ms: number): Promise<void> {
    const end = this.time + ms;
    for (;;) {
      await flush();
      let next: { id: number; at: number; fn: () => void; order: number } | undefined;
      for (const [id, t] of this.timers) {
        if (t.at <= end && (!next || t.at < next.at || (t.at === next.at && t.order < next.order))) next = { id, ...t };
      }
      if (!next) break;
      this.timers.delete(next.id);
      this.time = Math.max(this.time, next.at);
      next.fn();
    }
    this.time = end;
    await flush();
  }
}

/** Let pending promise callbacks run. */
export async function flush(): Promise<void> {
  for (let i = 0; i < 8; i++) await Promise.resolve();
}

export class FakeSocket implements SocketLike {
  binaryType?: string;
  readyState = 0;
  onopen: ((event: unknown) => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: ((event: { code?: number; reason?: string }) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  /** Everything the client sent, in order. */
  readonly sent: (string | Uint8Array)[] = [];
  closedByClient = false;

  constructor(readonly url: string) {}

  send(data: string | Uint8Array): void {
    if (this.readyState !== 1) throw new Error("socket is not open");
    this.sent.push(data);
    this.onSend?.(data);
  }

  close(): void {
    this.closedByClient = true;
    this.readyState = 3;
  }

  /** Hook for a scripted server. */
  onSend?: (data: string | Uint8Array) => void;

  // ── the server side ──

  open(): void {
    this.readyState = 1;
    this.onopen?.({});
  }

  /** The upgrade was refused, or the socket died. */
  fail(code = 1006): void {
    this.readyState = 3;
    this.onclose?.({ code, reason: "" });
  }

  text(data: string): void {
    this.onmessage?.({ data });
  }

  json(frame: unknown): void {
    this.text(JSON.stringify(frame));
  }

  binary(bytes: Uint8Array): void {
    this.onmessage?.({ data: bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) });
  }

  rpc(envelope: unknown): void {
    this.binary(encodeFrame({ s: KIND_RPC, k: KIND_RPC }, encodeText(JSON.stringify(envelope))));
  }

  echo(): void {
    this.binary(encodeFrame({ s: KIND_ECHO, k: KIND_ECHO }));
  }

  relay(error: string, s = ""): void {
    this.binary(encodeFrame({ s, k: KIND_RELAY }, encodeText(JSON.stringify({ error }))));
  }

  /** Text frames the client sent, parsed as JSON where they are JSON. */
  sentJson(): Record<string, unknown>[] {
    const out: Record<string, unknown>[] = [];
    for (const data of this.sent) {
      if (typeof data !== "string" || data === "ping") continue;
      try {
        out.push(JSON.parse(data) as Record<string, unknown>);
      } catch {
        // not JSON
      }
    }
    return out;
  }

  /** RPC envelopes the client sent over binary device frames. */
  sentRpc(): Record<string, unknown>[] {
    const out: Record<string, unknown>[] = [];
    for (const data of this.sent) {
      if (typeof data === "string") continue;
      const frame = decodeFrame(data);
      if (frame.header.k !== KIND_RPC) continue;
      for (const line of decodeText(frame.payload).split("\n")) if (line.trim()) out.push(JSON.parse(line) as Record<string, unknown>);
    }
    return out;
  }

  sentKinds(): string[] {
    return this.sent.map((data) => (typeof data === "string" ? `text:${data}` : decodeFrame(data).header.k));
  }
}

/** A socket factory that records every socket it made. */
export function fakeSockets(): { create: (url: string) => FakeSocket; all: FakeSocket[]; last(): FakeSocket } {
  const all: FakeSocket[] = [];
  return {
    all,
    create(url) {
      const socket = new FakeSocket(url);
      all.push(socket);
      return socket;
    },
    last() {
      const socket = all[all.length - 1];
      if (!socket) throw new Error("no socket was created");
      return socket;
    },
  };
}

/**
 * Play an engine behind a relay socket: answers the readiness probe and the canary, and
 * lets the test answer the rest. Returns the envelopes it did not answer itself.
 */
export function engineBehind(socket: FakeSocket, options: { harnesses?: unknown[]; devices?: unknown[] } = {}): { calls: Record<string, unknown>[] } {
  const calls: Record<string, unknown>[] = [];
  socket.onSend = (data) => {
    if (typeof data === "string") {
      if (data === "ping") socket.text("pong");
      return;
    }
    const frame = decodeFrame(data);
    if (frame.header.k === KIND_ECHO) {
      socket.echo();
      return;
    }
    if (frame.header.k !== KIND_RPC) return;
    for (const line of decodeText(frame.payload).split("\n")) {
      if (!line.trim()) continue;
      const envelope = JSON.parse(line) as Record<string, unknown>;
      const params = (envelope.params ?? {}) as Record<string, unknown>;
      if (envelope.method === "ListHarnesses" && params.readinessProbe === true && params.targetDeviceId === undefined) {
        socket.rpc({ id: envelope.id, ok: options.harnesses ?? [] });
      } else if (envelope.method === "WatchDevices") {
        socket.rpc({ id: envelope.id, item: options.devices ?? [] });
      } else {
        calls.push(envelope);
      }
    }
  };
  return { calls };
}

/**
 * Play an engine that takes Direct Link through the relay (`dl` frames): the resume
 * handshake with `hostKey`, then sealed RPC. `accept` sees the client's static key and can
 * turn it down (the engine closes the conn with an empty `dl` frame). Answers echoes, the
 * readiness probe and the canary, like `engineBehind`.
 */
export function dlEngineBehind(
  socket: FakeSocket,
  hostKey: DhKey,
  options: { harnesses?: unknown[]; devices?: unknown[]; accept?: (clientKey: Uint8Array) => boolean } = {},
): {
  calls: Record<string, unknown>[];
  /** Envelopes the engine opened, controls included. */
  opened: string[];
  clientKey(): Uint8Array | undefined;
  reply(envelope: unknown): void;
  revoke(): void;
  plaintext(envelope: unknown): void;
  /** The handshake is done and the client's first transport message came. */
  ready(): boolean;
} {
  const calls: Record<string, unknown>[] = [];
  const opened: string[] = [];
  const responder = new IkResponder({ s: hostKey, prologue: encodeText(RESUME_PRELUDE), ephemeral: nobleEphemeral });
  let step: "prelude" | "one" | "open" = "prelude";
  let session: NoiseSession | undefined;
  let first = false;
  let chain = Promise.resolve();
  const dl = (payload: Uint8Array) => socket.binary(encodeFrame({ s: KIND_DL, k: KIND_DL }, payload));
  const seal = (text: string) => {
    for (const m of session!.seal(encodeText(text))) dl(m);
  };
  const handle = async (payload: Uint8Array) => {
    if (step === "prelude") {
      if (decodeText(payload) !== RESUME_PRELUDE) throw new Error(`bad prelude ${decodeText(payload)}`);
      step = "one";
      return;
    }
    if (step === "one") {
      await responder.readMessageOne(payload);
      if (options.accept && !options.accept(responder.remoteStatic!)) {
        dl(new Uint8Array(0));
        return;
      }
      dl(await responder.writeMessageTwo());
      session = responder.session();
      step = "open";
      return;
    }
    if (payload.length === 0) return;
    const envelope = session!.open(payload);
    if (!envelope) return;
    const text = decodeText(envelope);
    opened.push(text);
    first = true;
    if (text === CONTROL_ECHO) return seal(CONTROL_ECHO);
    const call = JSON.parse(text) as Record<string, unknown>;
    const params = (call.params ?? {}) as Record<string, unknown>;
    if (call.method === "ListHarnesses" && params.readinessProbe === true) seal(JSON.stringify({ id: call.id, ok: options.harnesses ?? [] }));
    else if (call.method === "WatchDevices") seal(JSON.stringify({ id: call.id, item: options.devices ?? [] }));
    else calls.push(call);
  };
  socket.onSend = (data) => {
    if (typeof data === "string") {
      if (data === "ping") socket.text("pong");
      return;
    }
    const frame = decodeFrame(data);
    if (frame.header.k === KIND_ECHO) return socket.echo();
    if (frame.header.k !== KIND_DL) return;
    const payload = frame.payload.slice();
    // A handshake the engine can't finish (another key) closes the conn, as the host does.
    chain = chain.then(() => handle(payload)).catch(() => dl(new Uint8Array(0)));
  };
  return {
    calls,
    opened,
    clientKey: () => responder.remoteStatic,
    reply: (envelope) => seal(JSON.stringify(envelope)),
    revoke: () => seal(CONTROL_REVOKED),
    plaintext: (envelope) => socket.rpc(envelope),
    ready: () => first,
  };
}
