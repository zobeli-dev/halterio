// The registry room socket (registry-and-bff §A1–A3, §A7):
//   {edgeWs}/registry/{orgId}/ws?ticket={single-use ticket}&device={web-xxxxxxxx}
// (`?token={jwt}` only with an edge from before tickets, ticket.ts).
// JSON text frames. `hello {cursor, device, watch?}` first; the room answers `state`, then
// sends `rows`, `presence`, `ack`, `probe-ok` and `error`, and with `watch: ["devices"]`
// the account device directory as `devices` whenever it changes.
//
// The browser is a viewer, not a device: it sends `hello`, `push` and `probe` and NEVER a
// `presence` frame, so it creates neither a presence entry nor a `devices` row.
//
// Liveness: `state` must follow `hello` within 15 s. After 90 s without a protocol frame
// (and when the tab becomes visible or the network returns) it sends `probe` and expects
// any frame within 10 s. Reconnect backs off 250 ms → 16 s and resets after a session
// that lived 30 s. A `rows` frame that skips a seq reconnects with the old cursor, which
// backfills. The status reads "reconnecting" only after 4 s of continuous disconnection.

import { jitter, systemClock, type Clock } from "./clock";
import { encodeComponent } from "./ids";
import type { RegistryReplica, RowsFrame, StateFrame } from "./registry-replica";
import { browserSocketFactory, type SocketFactory, type SocketLike } from "./relay-link";
import { tokenParam, type TicketSource } from "./ticket";
import { TokenError, type TokenSource } from "./token";

export type RegistrySocketStatus = "connecting" | "connected" | "reconnecting" | "offline";

export const HELLO_DEADLINE_MS = 15_000;
export const PROBE_QUIET_MS = 90_000;
export const PROBE_DEADLINE_MS = 10_000;
export const BACKOFF_BASE_MS = 250;
export const BACKOFF_CAP_MS = 16_000;
export const STABLE_RESET_MS = 30_000;
export const OFFLINE_RECHECK_MS = 30_000;
export const DEGRADE_GRACE_MS = 4_000;
/** After a `state`, a device with no presence entry is "unknown", not offline, for this long. */
export const PRESENCE_GRACE_MS = 15_000;
const CONNECT_TIMEOUT_MS = 20_000;

export interface RegistrySocketOptions {
  replica: RegistryReplica;
  tokens: TokenSource;
  /** `web-{8 hex}`: stable per browser profile. */
  deviceId: string;
  createSocket?: SocketFactory;
  clock?: Clock;
  random?: () => number;
  /** `navigator.onLine`. Default: always online. */
  isOnline?: () => boolean;
  /** Rows, presence or the pending overlay changed. */
  onChange?: () => void;
  onStatus?: (status: RegistrySocketStatus) => void;
  /** A live presence beat for a device (not from `state`). */
  onPresence?: (deviceId: string) => void;
  onSignedOut?: () => void;
  /** Single-use tickets for the upgrade. Without one the token goes in the URL (tests). */
  tickets?: TicketSource;
  /** The account device directory changed (asks for `devices` frames in the hello). */
  onDirectory?: (devices: unknown[], lock?: unknown) => void;
}

export class RegistrySocket {
  private readonly replica: RegistryReplica;
  private readonly clock: Clock;
  private readonly random: () => number;
  private readonly createSocket: SocketFactory;

  private socket: SocketLike | undefined;
  private generation = 0;
  private running = false;
  private ready = false;
  private everReady = false;
  private backoff = BACKOFF_BASE_MS;
  private joinedAt = 0;
  private downSince: number | undefined;
  private lastStateAt: number | undefined;
  private reported: RegistrySocketStatus = "connecting";

  private retryTimer: unknown;
  private deadlineTimer: unknown;
  private quietTimer: unknown;
  private graceTimer: unknown;
  private probing = false;

  constructor(private readonly options: RegistrySocketOptions) {
    this.replica = options.replica;
    this.clock = options.clock ?? systemClock;
    this.random = options.random ?? Math.random;
    this.createSocket = options.createSocket ?? browserSocketFactory;
  }

  get status(): RegistrySocketStatus {
    return this.reported;
  }

  /** The socket has its `state` and is live. */
  get connected(): boolean {
    return this.ready;
  }

  /** False during the grace after a `state` (and while never connected): a missing beat is not "offline" yet. */
  presenceWarm(now: number = this.clock.now()): boolean {
    return this.lastStateAt !== undefined && now - this.lastStateAt >= PRESENCE_GRACE_MS;
  }

  start(): void {
    if (this.running) return;
    this.running = true;
    this.downSince = this.clock.now();
    this.dial();
  }

  stop(): void {
    if (!this.running) return;
    this.running = false;
    this.teardown();
    this.clearTimer("retryTimer");
    this.clearTimer("graceTimer");
    this.ready = false;
  }

  /** Dial now: the network is back, or the person asked. */
  reconnectNow(): void {
    if (!this.running) return;
    this.backoff = BACKOFF_BASE_MS;
    if (this.ready) {
      this.probe();
      return;
    }
    if (this.socket) return; // a dial is under way
    this.clearTimer("retryTimer");
    this.dial();
  }

  /** Check the socket is alive: the tab became visible, or a timer gap suggests it slept. */
  probe(): void {
    if (!this.ready || this.probing || !this.socket) return;
    this.probing = true;
    this.send({ t: "probe" });
    const gen = this.generation;
    this.clearTimer("deadlineTimer");
    this.deadlineTimer = this.clock.setTimeout(() => this.lost(gen), PROBE_DEADLINE_MS);
  }

  /** Send every batch that is not in flight. Called after a write; a no-op while disconnected. */
  flush(): void {
    if (!this.ready) return;
    for (const batch of this.replica.takeUnsent()) this.send({ t: "push", batch: batch.batch, ops: batch.ops });
  }

  // ── connection ──

  private dial(): void {
    if (!this.running) return;
    if (this.options.isOnline && !this.options.isOnline()) {
      this.report();
      this.retryTimer = this.clock.setTimeout(() => this.dial(), OFFLINE_RECHECK_MS);
      return;
    }
    const gen = ++this.generation;
    this.report();
    void this.open(gen);
  }

  private async open(gen: number): Promise<void> {
    let url: string;
    try {
      const token = await this.options.tokens.get();
      if (gen !== this.generation || !this.running) return;
      const path = `/registry/${encodeComponent(token.org.id)}/ws`;
      const auth = this.options.tickets ? await this.options.tickets.authParam(path, token) : tokenParam(token);
      if (gen !== this.generation || !this.running) return;
      url = `${token.edgeWs}${path}?${auth}&device=${encodeComponent(this.options.deviceId)}`;
    } catch (error) {
      if (gen !== this.generation || !this.running) return;
      if (error instanceof TokenError && error.code === "signedOut") this.options.onSignedOut?.();
      this.lost(gen);
      return;
    }
    let socket: SocketLike;
    try {
      socket = this.createSocket(url);
    } catch {
      this.lost(gen);
      return;
    }
    this.socket = socket;
    let opened = false;
    this.deadlineTimer = this.clock.setTimeout(() => this.lost(gen), CONNECT_TIMEOUT_MS);
    socket.onopen = () => {
      if (gen !== this.generation) return;
      opened = true;
      this.clearTimer("deadlineTimer");
      this.send({ t: "hello", cursor: this.replica.cursor, device: this.options.deviceId, ...(this.options.onDirectory ? { watch: ["devices"] } : {}) });
      this.deadlineTimer = this.clock.setTimeout(() => this.lost(gen), HELLO_DEADLINE_MS);
    };
    socket.onmessage = (event) => {
      if (gen === this.generation) this.onMessage(gen, event.data);
    };
    socket.onerror = () => {};
    socket.onclose = () => {
      if (gen !== this.generation) return;
      // Refused before the upgrade may be an expired token: fetch a new one next time.
      if (!opened) this.options.tokens.invalidate();
      this.lost(gen);
    };
  }

  private onMessage(gen: number, data: unknown): void {
    if (typeof data !== "string") return this.lost(gen);
    if (data === "pong") return; // answered by the runtime; never liveness
    let frame: Record<string, unknown>;
    try {
      const parsed = JSON.parse(data) as unknown;
      if (typeof parsed !== "object" || parsed === null) return this.lost(gen);
      frame = parsed as Record<string, unknown>;
    } catch {
      return this.lost(gen);
    }
    const now = this.clock.now();

    if (!this.ready) {
      // Anything before `state` is a stale broadcast.
      if (frame.t !== "state" || typeof frame.seq !== "number") return;
      this.clearTimer("deadlineTimer");
      this.replica.applyState(frame as unknown as StateFrame, now);
      this.ready = true;
      this.everReady = true;
      this.joinedAt = now;
      this.lastStateAt = now;
      this.downSince = undefined;
      this.clearTimer("graceTimer");
      this.probing = false;
      this.report();
      this.armQuiet(gen);
      this.flush();
      this.options.onChange?.();
      return;
    }

    // Any protocol frame is proof of life.
    this.probing = false;
    this.clearTimer("deadlineTimer");
    this.armQuiet(gen);

    switch (frame.t) {
      case "rows": {
        if (typeof frame.seq !== "number") return;
        const { gap } = this.replica.applyRows(frame as unknown as RowsFrame);
        this.options.onChange?.();
        if (gap) this.lost(gen);
        return;
      }
      case "presence": {
        if (typeof frame.device !== "string" || typeof frame.at !== "number") return;
        const before = this.replica.version;
        this.replica.notePresence(frame.device, frame.at, now);
        this.options.onPresence?.(frame.device);
        if (this.replica.version !== before) this.options.onChange?.();
        return;
      }
      case "ack": {
        // Never advance the cursor from an ack: other devices' batches may sit before it.
        if (typeof frame.batch === "string" && this.replica.ack(frame.batch)) this.options.onChange?.();
        return;
      }
      case "error": {
        const code = typeof frame.code === "string" ? frame.code : "";
        console.warn("[registry]", code, frame.message);
        if ((code === "invalid_op" || code === "bad_push") && this.replica.dropOldestInFlight()) this.options.onChange?.();
        return;
      }
      case "devices": {
        if (Array.isArray(frame.devices)) this.options.onDirectory?.(frame.devices, frame.lock);
        return;
      }
      default:
        return; // probe-ok, a late state, kinds from a newer room
    }
  }

  private armQuiet(gen: number): void {
    this.clearTimer("quietTimer");
    this.quietTimer = this.clock.setTimeout(() => {
      if (gen === this.generation) this.probe();
    }, PROBE_QUIET_MS);
  }

  /** The socket is finished for any reason: reconnect with backoff. */
  private lost(gen: number): void {
    if (gen !== this.generation || !this.running) return;
    const now = this.clock.now();
    const lived = this.ready ? now - this.joinedAt : 0;
    this.teardown();
    this.ready = false;
    this.replica.resetInFlight();
    if (this.downSince === undefined) this.downSince = now;
    if (lived >= STABLE_RESET_MS) this.backoff = BACKOFF_BASE_MS;
    const delay = jitter(this.backoff, 0.2, this.random);
    this.backoff = Math.min(BACKOFF_CAP_MS, this.backoff * 2);
    this.report();
    this.retryTimer = this.clock.setTimeout(() => {
      this.retryTimer = undefined;
      this.dial();
    }, delay);
  }

  private teardown(): void {
    this.generation++;
    this.clearTimer("deadlineTimer");
    this.clearTimer("quietTimer");
    this.probing = false;
    const socket = this.socket;
    this.socket = undefined;
    if (socket) {
      socket.onopen = socket.onmessage = socket.onclose = socket.onerror = null;
      try {
        socket.close(1000, "");
      } catch {
        // already closed
      }
    }
  }

  private send(frame: unknown): void {
    try {
      this.socket?.send(JSON.stringify(frame));
    } catch {
      // the close handler follows
    }
  }

  private clearTimer(name: "retryTimer" | "deadlineTimer" | "quietTimer" | "graceTimer"): void {
    if (this[name] !== undefined) this.clock.clearTimeout(this[name]);
    this[name] = undefined;
  }

  /** Work out the status to show and tell the listener when it changed. */
  private report(): void {
    let next: RegistrySocketStatus;
    const now = this.clock.now();
    if (this.ready) next = "connected";
    else if (this.options.isOnline && !this.options.isOnline()) next = "offline";
    else if (!this.everReady) next = "connecting";
    else if (this.downSince !== undefined && now - this.downSince >= DEGRADE_GRACE_MS) next = "reconnecting";
    else {
      // Inside the grace: keep saying "connected", and look again when it runs out.
      next = this.reported === "reconnecting" ? "reconnecting" : "connected";
      if (this.graceTimer === undefined && this.downSince !== undefined) {
        this.graceTimer = this.clock.setTimeout(() => {
          this.graceTimer = undefined;
          if (this.running) this.report();
        }, DEGRADE_GRACE_MS - (now - this.downSince) + 1);
      }
    }
    if (next === this.reported) return;
    this.reported = next;
    this.options.onStatus?.(next);
  }
}
