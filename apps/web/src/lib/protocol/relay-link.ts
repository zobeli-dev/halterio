// One RPC pipe to one engine over the account relay (relay-surface §2):
//   {edgeWs}/device/{deviceId}/ws?role=client&connId={uuid}&ticket={single-use ticket}
// (`&token={jwt}` only with an edge from before tickets, ticket.ts).
//
// Two ways to carry RPC on that socket (docs/design/one-connection-model.md §5.1, §7):
//   - **Direct Link (`dl` frames)**, when the computer advertises `relay-noise-v1`:
//     the resume prelude, the Noise `IK` handshake with the computer's key from the
//     account directory, then sealed envelopes (noise.ts), exactly what link.rs sends.
//     The edge carries ciphertext, and the computer checks this browser's scopes. Its
//     keepalive is link.rs's: a sealed `{"remote":"echo"}` at once and every 10 s, which
//     the computer echoes; `{"remote":"revoked"}` means this browser was removed there.
//   - **Plaintext `rpc` frames**, only for computers without the capability (until P6).
//   `secure` decides per dial; a computer that speaks Direct Link is never sent
//   plaintext, whatever goes wrong.
//
// What it does, in the Rust client's footsteps (crates/rpc/src/device_room.rs):
//   - a fresh token and a fresh connId for every socket;
//   - on open: one `echo` frame, then the readiness probe `ListHarnesses {readinessProbe}`
//     (10 s). The join succeeds with the host offline, so only the probe's answer means
//     "connected"; its reply is the device's agent list;
//   - every 10 s a text `ping` (the only transport keepalive a browser has) and an `echo`.
//     No inbound bytes for 25 s, or no echo and no rpc frame for 20 s once the host has
//     echoed, drops the socket;
//   - the relay's control frames (`k: " relay"`): `host_offline` and `host_closed` fail
//     every pending call, end every stream and drop the socket;
//   - a canary: one `WatchDevices` stream per socket, which every engine re-emits at least
//     every 15 s. 45 s of silence while echoes still arrive means the host replaced its
//     socket and every stream died without a word (§2.10): drop and redial;
//   - reconnect after 1.5 s, 3 s, then 5 s doubling to 60 s, with jitter; `nudge()` (the
//     network is back, the tab is visible, a presence beat arrived) redials at once;
//   - subscriptions are resubscribed on every new socket. Every watch stream opens with a
//     full snapshot, so there is nothing to resume.
// A link dials only while something needs it and closes after a minute without use.

import { jitter, systemClock, type Clock } from "./clock";
import { decodeFrame, decodeText, encodeFrame, encodeText, KIND_DL, KIND_ECHO, KIND_RELAY, KIND_RPC } from "./frame";
import { encodeComponent, uuid } from "./ids";
import { CONTROL_ECHO, controlOf, IkInitiator, RESUME_PRELUDE, type DhKey, type EphemeralSource, type NoiseSession } from "./noise";
import { RpcClient, RpcError, type CallOptions } from "./rpc";
import { tokenParam, type TicketSource } from "./ticket";
import { TokenError, type TokenSource } from "./token";

export type RelayLinkStatus = "idle" | "connecting" | "connected" | "offline" | "backoff";

/** The part of a WebSocket the protocol layer uses, so tests can pass a fake. */
export interface SocketLike {
  binaryType?: string;
  readonly readyState: number;
  send(data: string | Uint8Array): void;
  close(code?: number, reason?: string): void;
  onopen: ((event: unknown) => void) | null;
  onmessage: ((event: { data: unknown }) => void) | null;
  onclose: ((event: { code?: number; reason?: string }) => void) | null;
  onerror: ((event: unknown) => void) | null;
}

export type SocketFactory = (url: string) => SocketLike;

export const browserSocketFactory: SocketFactory = (url) => new WebSocket(url) as unknown as SocketLike;

export const PING_INTERVAL_MS = 10_000;
export const SILENCE_LEASE_MS = 25_000;
export const ECHO_DEADLINE_MS = 20_000;
export const CONNECT_TIMEOUT_MS = 15_000;
export const PROBE_TIMEOUT_MS = 10_000;
export const CANARY_SILENCE_MS = 45_000;
export const IDLE_CLOSE_MS = 60_000;
/** A device known to be offline is looked at again this often when nothing is waiting on it. */
export const OFFLINE_RECHECK_MS = 60_000;
export const STREAM_RETRY_MS = 2_000;
const CALL_REDIAL_FLOOR_MS = 1_500;
/** The longest a waiting call waits between its attempts. */
const CALL_RETRY_MAX_MS = 3_000;
/** How long a failed link is kept out of routing unless it connects: this, doubling per failure in a row, up to the max. */
const RECENT_FAILURE_MS = 60_000;
const RECENT_FAILURE_MAX_MS = 600_000;

/** The delay before reconnect attempt number `failures` (1-based), before jitter. */
export function reconnectDelay(failures: number): number {
  if (failures <= 1) return 1_500;
  if (failures === 2) return 3_000;
  return Math.min(60_000, 5_000 * 2 ** (failures - 3));
}

/**
 * How to carry RPC to a device: plaintext `rpc` frames, Direct Link (`dl` frames) with
 * this browser's key and the device's, or not at all (`reason` is the link's error).
 */
export type SecureRoute = { kind: "plain" } | { kind: "noise"; key: DhKey; hostKey: Uint8Array; ephemeral?: EphemeralSource } | { kind: "refuse"; reason: string };

/** A link's error when the computer turned the handshake down: it doesn't list this browser (yet). */
export const SECURE_REFUSED = "secure_refused";
/** A link's error when the computer said this browser was removed there. */
export const SECURE_REVOKED = "secure_revoked";

/** What `GET /device/{id}/status` says, for telling a refused join from a network failure. */
export type DeviceStatusAnswer = "connected" | "disconnected" | "forbidden" | "unknown";

export interface RelayLinkOptions {
  deviceId: string;
  tokens: TokenSource;
  createSocket?: SocketFactory;
  clock?: Clock;
  random?: () => number;
  /** Asked when a socket closes before it opened (a browser cannot read the HTTP status). */
  deviceStatus?: (deviceId: string) => Promise<DeviceStatusAnswer>;
  onStatus?: (status: RelayLinkStatus, link: RelayLink) => void;
  /** Every `WatchDevices` item of the canary stream. */
  onDevices?: (devices: unknown, link: RelayLink) => void;
  /** The token source said the session is over. */
  onSignedOut?: () => void;
  /** Single-use tickets for the upgrade. Without one the token goes in the URL (tests). */
  tickets?: TicketSource;
  /** Plaintext or Direct Link, asked before every dial. Without one: plaintext (tests). */
  secure?: (deviceId: string) => Promise<SecureRoute>;
  /** The computer turned this browser's Direct Link down (`SECURE_REFUSED`, `SECURE_REVOKED`). */
  onSecureRefused?: (deviceId: string, why: string) => void;
}

/** The Direct Link session on the current socket. */
interface DlState {
  phase: "handshake" | "open";
  initiator: IkInitiator;
  session?: NoiseSession;
  /** Frames that came while the handshake's DH was running. */
  backlog: Uint8Array[];
  busy: boolean;
}

export interface SubscriptionHandlers<T = unknown> {
  /** A new stream is starting (first subscribe, reconnect, restart): expect a fresh snapshot. */
  onOpen?(): void;
  onItem(item: T): void;
  /** The stream ended or the link dropped. `willRetry` false = the host refuses this stream for good. */
  onDown?(error: Error, willRetry: boolean): void;
}

export interface Subscription {
  /** Cancel now and subscribe again (a transcript desync). */
  restart(): void;
  close(): void;
}

interface Sub {
  method: string;
  params: unknown | (() => unknown);
  handlers: SubscriptionHandlers;
  retryMs: number;
  stream?: { cancel(): void };
  timer?: unknown;
  failures: number;
  gotItem: boolean;
  closed: boolean;
}

interface Waiter {
  resolve(rpc: RpcClient): void;
  reject(error: Error): void;
  attemptsLeft: number;
}

export class RelayLink {
  readonly deviceId: string;
  private readonly clock: Clock;
  private readonly random: () => number;
  private readonly createSocket: SocketFactory;

  private state: RelayLinkStatus = "idle";
  private socket: SocketLike | undefined;
  private rpc: RpcClient | undefined;
  /** Bumped whenever the current socket stops being current, so its late callbacks do nothing. */
  private generation = 0;
  private failures = 0;
  /** When the last attempt failed, and how many failed in a row; cleared only by a connection that worked (a nudge keeps them). */
  private failedAt = 0;
  private failStreak = 0;
  private lastAttemptAt = Number.NEGATIVE_INFINITY;
  private error: Error | undefined;
  private retryTimer: unknown;
  private tickTimer: unknown;
  private connectTimer: unknown;

  private readonly subs = new Set<Sub>();
  private waiters: Waiter[] = [];
  private keepAlive = false;
  private activeCalls = 0;
  private lastUseAt = 0;
  private disposed = false;

  private lastInboundAt = 0;
  private lastEchoAt = 0;
  private echoSeen = false;
  private lastCanaryAt = 0;
  private canaryOn = false;
  private canary: { cancel(): void } | undefined;
  private agents: unknown[] | undefined;
  /** How the current socket carries RPC, decided at dial time. */
  private route: SecureRoute = { kind: "plain" };
  private dl: DlState | undefined;

  constructor(private readonly options: RelayLinkOptions) {
    this.deviceId = options.deviceId;
    this.clock = options.clock ?? systemClock;
    this.random = options.random ?? Math.random;
    this.createSocket = options.createSocket ?? browserSocketFactory;
  }

  get status(): RelayLinkStatus {
    return this.state;
  }

  /**
   * The link failed recently and has not connected since: within a minute after one
   * failure, doubling with each failure in a row up to ten. Presence beats nudge a failing
   * link to dial again; this keeps callers from routing to it meanwhile.
   */
  get recentlyFailed(): boolean {
    if (this.failedAt === 0) return false;
    const window = Math.min(RECENT_FAILURE_MAX_MS, RECENT_FAILURE_MS * 2 ** Math.max(0, this.failStreak - 1));
    return this.clock.now() - this.failedAt < window;
  }

  /** Why the link is not connected, when it is not. */
  get lastError(): Error | undefined {
    return this.error;
  }

  /** The readiness probe's reply: the device's `HarnessDescriptor[]`. Undefined until connected once. */
  get harnesses(): unknown[] | undefined {
    return this.agents;
  }

  /** The current or last connection runs over Direct Link (Noise through the relay). */
  get secured(): boolean {
    return this.route.kind === "noise";
  }

  /** Keep the link up with nothing subscribed (the home engine). */
  setKeepAlive(on: boolean): void {
    this.keepAlive = on;
    if (on) this.connect();
  }

  /** Dial if the link is down and not waiting out a fresh failure. */
  connect(): void {
    if (this.disposed || this.state === "connected" || this.state === "connecting") return;
    if (this.state === "idle" || this.clock.now() - this.lastAttemptAt >= CALL_REDIAL_FLOOR_MS) this.dial();
    else this.scheduleRetry();
  }

  /** Something says the device may be back: forget the backoff and look now. */
  nudge(): void {
    if (this.disposed) return;
    this.failures = 0;
    if (this.state === "offline") this.dial();
    else if (this.state === "backoff") {
      if (this.hasDemand()) this.dial();
      else this.toIdle();
    }
  }

  async call<T = unknown>(method: string, params?: unknown, options?: CallOptions): Promise<T> {
    this.activeCalls++;
    this.lastUseAt = this.clock.now();
    try {
      const rpc = await this.ready();
      return await rpc.call<T>(method, params, options);
    } finally {
      this.activeCalls--;
      this.lastUseAt = this.clock.now();
    }
  }

  /**
   * A stream that outlives sockets: started when the link is connected, started again
   * after every reconnect, and 2 s after it ends on its own (backing off to 30 s while it
   * keeps ending without an item).
   */
  subscribe<T = unknown>(
    method: string,
    params: unknown | (() => unknown),
    handlers: SubscriptionHandlers<T>,
    options: { retryMs?: number } = {},
  ): Subscription {
    const sub: Sub = {
      method,
      params,
      handlers: handlers as SubscriptionHandlers,
      retryMs: options.retryMs ?? STREAM_RETRY_MS,
      failures: 0,
      gotItem: false,
      closed: false,
    };
    this.subs.add(sub);
    this.lastUseAt = this.clock.now();
    if (this.state === "connected") this.startSub(sub);
    else this.connect();
    return {
      restart: () => {
        if (sub.closed) return;
        this.stopSub(sub);
        this.startSub(sub);
      },
      close: () => {
        if (sub.closed) return;
        sub.closed = true;
        this.stopSub(sub);
        this.subs.delete(sub);
        this.lastUseAt = this.clock.now();
      },
    };
  }

  /** Close for good. Pending calls fail; subscriptions are told once. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.teardown("closed");
    for (const sub of this.subs) {
      sub.closed = true;
      if (sub.timer !== undefined) this.clock.clearTimeout(sub.timer);
    }
    this.subs.clear();
    const waiters = this.waiters;
    this.waiters = [];
    for (const w of waiters) w.reject(new Error("connection closed (link disposed)"));
    this.setState("idle");
  }

  // ── connection ──

  private hasDemand(): boolean {
    return this.keepAlive || this.subs.size > 0 || this.waiters.length > 0 || this.activeCalls > 0;
  }

  private ready(): Promise<RpcClient> {
    if (this.disposed) return Promise.reject(new Error("connection closed (link disposed)"));
    if (this.state === "connected" && this.rpc) return Promise.resolve(this.rpc);
    return new Promise<RpcClient>((resolve, reject) => {
      const down = this.state === "offline" || this.state === "backoff";
      if (down && this.clock.now() - this.lastAttemptAt < CALL_REDIAL_FLOOR_MS) {
        reject(this.unreachable());
        return;
      }
      this.waiters.push({ resolve, reject, attemptsLeft: 2 });
      if (this.state !== "connecting") this.dial();
    });
  }

  private unreachable(): Error {
    const why = this.error?.message ?? "unreachable";
    return new Error(`peer ${this.deviceId}: unreachable (${why})`);
  }

  private dial(): void {
    if (this.disposed) return;
    this.clearRetry();
    const gen = ++this.generation;
    this.lastAttemptAt = this.clock.now();
    this.setState("connecting");
    void this.open(gen);
  }

  private async open(gen: number): Promise<void> {
    let url: string;
    try {
      const token = await this.options.tokens.get();
      if (gen !== this.generation) return;
      const route: SecureRoute = this.options.secure ? await this.options.secure(this.deviceId) : { kind: "plain" };
      if (gen !== this.generation) return;
      if (route.kind === "refuse") {
        this.drop(gen, route.reason, "backoff");
        return;
      }
      this.route = route;
      const path = `/device/${encodeComponent(this.deviceId)}/ws`;
      const auth = this.options.tickets ? await this.options.tickets.authParam(path, token) : tokenParam(token);
      if (gen !== this.generation) return;
      url = `${token.edgeWs}${path}?role=client&connId=${uuid()}&${auth}`;
    } catch (error) {
      if (gen !== this.generation) return;
      if (error instanceof TokenError && error.code === "signedOut") {
        this.options.onSignedOut?.();
        this.drop(gen, "signed_out", "backoff");
      } else {
        this.drop(gen, error instanceof Error ? error.message : String(error), "backoff");
      }
      return;
    }

    let socket: SocketLike;
    try {
      socket = this.createSocket(url);
      socket.binaryType = "arraybuffer";
    } catch (error) {
      this.drop(gen, `cannot reach device ${this.deviceId}: ${error instanceof Error ? error.message : String(error)}`, "backoff");
      return;
    }
    this.socket = socket;
    let opened = false;
    this.connectTimer = this.clock.setTimeout(() => this.drop(gen, `cannot reach device ${this.deviceId}: connect timed out`, "backoff"), CONNECT_TIMEOUT_MS);
    socket.onopen = () => {
      if (gen !== this.generation) return;
      opened = true;
      this.clearConnectTimer();
      this.onOpen(gen, socket);
    };
    socket.onmessage = (event) => {
      if (gen === this.generation) this.onMessage(gen, event.data);
    };
    socket.onerror = () => {};
    socket.onclose = () => {
      if (gen !== this.generation) return;
      this.clearConnectTimer();
      if (opened) {
        this.drop(gen, "connection lost", "backoff");
        return;
      }
      // Refused before the upgrade: a bad token (401), a device that never hosted or is
      // someone else's (403), or no network. The token may be the cause, so fetch a new one.
      this.options.tokens.invalidate();
      const ask = this.options.deviceStatus;
      if (!ask) {
        this.drop(gen, `cannot reach device ${this.deviceId}`, "backoff");
        return;
      }
      ask(this.deviceId).then(
        (answer) => {
          if (answer === "forbidden") this.drop(gen, `device is offline (${this.deviceId} has never been online)`, "offline");
          else if (answer === "disconnected") this.drop(gen, "host_offline", "offline");
          else this.drop(gen, `cannot reach device ${this.deviceId}`, "backoff");
        },
        () => this.drop(gen, `cannot reach device ${this.deviceId}`, "backoff"),
      );
    };
  }

  private onOpen(gen: number, socket: SocketLike): void {
    const now = this.clock.now();
    this.lastInboundAt = now;
    this.lastEchoAt = now;
    this.echoSeen = false;
    if (this.route.kind === "noise") {
      this.openSecure(gen, socket, this.route);
      return;
    }
    const rpc = new RpcClient((line) => socket.send(encodeFrame({ s: KIND_RPC, k: KIND_RPC }, encodeText(line))), this.clock);
    this.rpc = rpc;
    this.sendEcho(socket);
    this.scheduleTick(gen);
    this.probe(gen, rpc);
  }

  // ── Direct Link through the relay ──

  /** The prelude and message one; message two comes back as a `dl` frame (`onDl`). */
  private openSecure(gen: number, socket: SocketLike, route: { key: DhKey; hostKey: Uint8Array; ephemeral?: EphemeralSource }): void {
    const prelude = encodeText(RESUME_PRELUDE);
    const initiator = new IkInitiator({ s: route.key, rs: route.hostKey, prologue: prelude, ephemeral: route.ephemeral });
    this.dl = { phase: "handshake", initiator, backlog: [], busy: true };
    this.sendDl(socket, prelude);
    this.sendEcho(socket);
    this.scheduleTick(gen);
    // The handshake and the readiness probe share one deadline's worth each.
    this.connectTimer = this.clock.setTimeout(() => this.drop(gen, `peer ${this.deviceId}: secure connection timed out`, "backoff"), PROBE_TIMEOUT_MS);
    initiator.writeMessageOne().then(
      (message) => {
        if (gen !== this.generation || !this.dl) return;
        this.sendDl(socket, message);
        this.dl.busy = false;
        this.drainDl(gen, socket);
      },
      (error: unknown) => this.drop(gen, `peer ${this.deviceId}: secure connection failed (${error instanceof Error ? error.message : String(error)})`, "backoff"),
    );
  }

  private sendDl(socket: SocketLike, payload: Uint8Array): void {
    try {
      socket.send(encodeFrame({ s: KIND_DL, k: KIND_DL }, payload));
    } catch {
      // the close handler follows
    }
  }

  /** Seal one envelope on `dl`'s session; refused once that socket is no longer current. */
  private sendSealed(socket: SocketLike, dl: DlState, envelope: Uint8Array): void {
    if (this.dl !== dl || !dl.session) throw new Error("connection closed (no session)");
    for (const message of dl.session.seal(envelope)) this.sendDl(socket, message);
  }

  private onDl(gen: number, payload: Uint8Array): void {
    const dl = this.dl;
    const socket = this.socket;
    if (!dl || !socket) return;
    if (payload.length === 0) {
      // The computer closed the conn: during the handshake, that is its "no" to this key.
      if (dl.phase === "handshake") {
        this.options.onSecureRefused?.(this.deviceId, SECURE_REFUSED);
        this.drop(gen, `${SECURE_REFUSED}: ${this.deviceId}`, "backoff");
      } else this.drop(gen, "connection lost", "backoff");
      return;
    }
    dl.backlog.push(payload.slice());
    this.drainDl(gen, socket);
  }

  private drainDl(gen: number, socket: SocketLike): void {
    const dl = this.dl;
    if (!dl || dl.busy) return;
    while (dl.backlog.length > 0 && gen === this.generation && this.dl === dl) {
      const payload = dl.backlog.shift()!;
      if (dl.phase === "handshake") {
        dl.busy = true;
        dl.initiator.readMessageTwo(payload).then(
          () => {
            if (gen !== this.generation || this.dl !== dl) return;
            dl.session = dl.initiator.session();
            dl.phase = "open";
            dl.busy = false;
            this.clearConnectTimer();
            // The computer starts the session on its first transport message (R-09).
            this.sendSealed(socket, dl, encodeText(CONTROL_ECHO));
            const rpc = new RpcClient((line) => this.sendSealed(socket, dl, encodeText(line)), this.clock);
            this.rpc = rpc;
            this.probe(gen, rpc);
            this.drainDl(gen, socket);
          },
          () => this.drop(gen, `peer ${this.deviceId}: secure connection failed (the computer isn’t the one the account lists)`, "backoff"),
        );
        return;
      }
      let envelope: Uint8Array | undefined;
      try {
        envelope = dl.session!.open(payload);
      } catch {
        this.drop(gen, "connection lost (bad frame)", "backoff");
        return;
      }
      if (!envelope) continue;
      const control = controlOf(envelope);
      if (control === "echo") {
        this.echoSeen = true;
        this.lastEchoAt = this.clock.now();
      } else if (control === "revoked") {
        this.options.onSecureRefused?.(this.deviceId, SECURE_REVOKED);
        this.drop(gen, `${SECURE_REVOKED}: ${this.deviceId}`, "backoff");
        return;
      } else this.rpc?.receive(decodeText(envelope));
    }
  }

  /** The readiness probe; its answer means "connected". */
  private probe(gen: number, rpc: RpcClient): void {
    rpc.call<unknown>("ListHarnesses", { readinessProbe: true }, { timeoutMs: PROBE_TIMEOUT_MS }).then(
      (list) => {
        if (gen !== this.generation) return;
        if (Array.isArray(list)) this.agents = list;
        this.onReady(gen, rpc);
      },
      (error: unknown) => {
        if (gen !== this.generation) return;
        // An `err` reply still proves the engine is there.
        if (error instanceof RpcError && error.kind === "remote") this.onReady(gen, rpc);
        else this.drop(gen, `peer ${this.deviceId}: readiness check ${error instanceof RpcError && error.kind === "timeout" ? "timed out" : "failed"}`, "backoff");
      },
    );
  }

  private onReady(gen: number, rpc: RpcClient): void {
    this.failures = 0;
    this.failedAt = 0;
    this.failStreak = 0;
    this.error = undefined;
    this.lastUseAt = this.clock.now();
    this.lastCanaryAt = this.clock.now();
    this.canaryOn = true;
    this.setState("connected");
    if (gen !== this.generation) return;
    this.canary = rpc.stream("WatchDevices", {}, {
      onItem: (devices) => {
        this.lastCanaryAt = this.clock.now();
        this.options.onDevices?.(devices, this);
      },
      onEnd: (error) => {
        this.canary = undefined;
        // An engine without the stream cannot be watched this way; a stream that just
        // ended trips the silence check below.
        if (error?.kind === "remote") this.canaryOn = false;
      },
    });
    const waiters = this.waiters;
    this.waiters = [];
    for (const w of waiters) w.resolve(rpc);
    for (const sub of [...this.subs]) {
      if (gen !== this.generation) return;
      this.startSub(sub);
    }
  }

  private onMessage(gen: number, data: unknown): void {
    this.lastInboundAt = this.clock.now();
    if (typeof data === "string") return; // "pong": the edge is there, nothing more
    let bytes: Uint8Array;
    if (data instanceof Uint8Array) bytes = data;
    else if (data instanceof ArrayBuffer) bytes = new Uint8Array(data);
    else return;
    let frame;
    try {
      frame = decodeFrame(bytes);
    } catch {
      this.drop(gen, "connection lost (bad frame)", "backoff");
      return;
    }
    const kind = frame.header.k;
    if (kind === KIND_DL) {
      this.lastEchoAt = this.lastInboundAt;
      this.onDl(gen, frame.payload);
    } else if (kind === KIND_RPC) {
      // A computer reached over Direct Link never gets plaintext, and its replies aren't taken.
      if (this.route.kind === "noise") return;
      this.lastEchoAt = this.lastInboundAt;
      this.rpc?.receive(decodeText(frame.payload));
    } else if (kind === KIND_ECHO) {
      this.echoSeen = true;
      this.lastEchoAt = this.lastInboundAt;
    } else if (kind === KIND_RELAY) {
      let code = "";
      try {
        const body = JSON.parse(decodeText(frame.payload)) as { error?: unknown };
        if (typeof body.error === "string") code = body.error;
      } catch {
        // not a control frame we know
      }
      if (code === "host_offline" || code === "host_closed") this.drop(gen, code, "offline");
    }
  }

  private sendEcho(socket: SocketLike): void {
    try {
      socket.send(encodeFrame({ s: KIND_ECHO, k: KIND_ECHO }));
    } catch {
      // the close handler follows
    }
  }

  private scheduleTick(gen: number): void {
    this.tickTimer = this.clock.setTimeout(() => {
      if (gen !== this.generation) return;
      const now = this.clock.now();
      if (now - this.lastInboundAt > SILENCE_LEASE_MS) return this.drop(gen, "connection lost", "backoff");
      if (this.echoSeen && now - this.lastEchoAt > ECHO_DEADLINE_MS) return this.drop(gen, "host echo silent", "backoff");
      if (this.state === "connected") {
        if (this.canaryOn && now - this.lastCanaryAt > CANARY_SILENCE_MS) return this.drop(gen, "connection lost (streams stalled)", "backoff");
        if (!this.hasDemand() && now - this.lastUseAt > IDLE_CLOSE_MS) return this.toIdle();
      }
      const socket = this.socket;
      if (socket) {
        try {
          socket.send("ping");
        } catch {
          // the close handler follows
        }
        this.sendEcho(socket);
        // link.rs's keepalive: the computer drops a Direct Link silent for 25 s.
        if (this.dl?.phase === "open") {
          try {
            this.sendSealed(socket, this.dl, encodeText(CONTROL_ECHO));
          } catch {
            // the close handler follows
          }
        }
      }
      this.scheduleTick(gen);
    }, PING_INTERVAL_MS);
  }

  /** The current socket is finished. Fail what was pending, tell the streams, plan the next attempt. */
  private drop(gen: number, reason: string, next: "offline" | "backoff"): void {
    if (gen !== this.generation || this.disposed) return;
    this.failures++;
    this.failStreak++;
    this.failedAt = this.clock.now();
    this.error = new Error(reason);
    this.state = next; // before the teardown, so stream handlers see the link is down
    this.teardown(reason);
    const stay: Waiter[] = [];
    const failed: Waiter[] = [];
    for (const w of this.waiters) (--w.attemptsLeft > 0 ? stay : failed).push(w);
    this.waiters = stay;
    const error = next === "offline" && reason === "host_offline" ? new Error(`host_offline: ${this.deviceId}`) : this.unreachable();
    for (const w of failed) w.reject(error);
    this.options.onStatus?.(next, this);
    this.scheduleRetry();
  }

  private teardown(reason: string): void {
    this.generation++;
    this.clearConnectTimer();
    if (this.tickTimer !== undefined) this.clock.clearTimeout(this.tickTimer);
    this.tickTimer = undefined;
    this.canary = undefined;
    const socket = this.socket;
    this.socket = undefined;
    const rpc = this.rpc;
    this.rpc = undefined;
    const dl = this.dl;
    this.dl = undefined;
    if (socket) {
      // Tell the computer the Direct Link is over (an empty `dl` frame closes the conn).
      if (dl) this.sendDl(socket, new Uint8Array(0));
      socket.onopen = socket.onmessage = socket.onclose = socket.onerror = null;
      try {
        socket.close(1000, "");
      } catch {
        // already closed
      }
    }
    for (const sub of this.subs) {
      if (sub.timer !== undefined) this.clock.clearTimeout(sub.timer);
      sub.timer = undefined;
    }
    rpc?.close(reason);
  }

  private toIdle(): void {
    this.clearRetry();
    this.teardown("idle");
    this.setState("idle");
  }

  private scheduleRetry(): void {
    this.clearRetry();
    if (this.disposed || this.state === "connected" || this.state === "connecting" || this.state === "idle") return;
    const demand = this.hasDemand();
    // Seen offline and nothing needs it: stay offline with no timer (as the desktop's
    // LinkCache, which never redials on its own). The next call, or a presence beat
    // (`nudge`), dials again.
    if (this.state === "offline" && !demand) return;
    // A call waiting for this link gets its own short budget (the desktop's 1.5 s, then
    // 3 s), not the stream backoff, which can be a minute.
    const base = this.waiters.length > 0 ? Math.min(reconnectDelay(this.failures), CALL_RETRY_MAX_MS) : reconnectDelay(this.failures);
    this.retryTimer = this.clock.setTimeout(() => {
      this.retryTimer = undefined;
      if (this.disposed) return;
      // A link nobody needs stops trying (as the desktop's LinkCache does): the next call,
      // or a presence beat while something needs it, dials again. `recentlyFailed`
      // remembers the failure for routing meanwhile.
      if (this.hasDemand()) this.dial();
      else if (this.state !== "offline") this.toIdle();
    }, jitter(base, 0.2, this.random));
  }

  private clearRetry(): void {
    if (this.retryTimer !== undefined) this.clock.clearTimeout(this.retryTimer);
    this.retryTimer = undefined;
  }

  private clearConnectTimer(): void {
    if (this.connectTimer !== undefined) this.clock.clearTimeout(this.connectTimer);
    this.connectTimer = undefined;
  }

  private setState(next: RelayLinkStatus): void {
    if (this.state === next) return;
    this.state = next;
    this.options.onStatus?.(next, this);
  }

  // ── subscriptions ──

  private startSub(sub: Sub): void {
    if (sub.closed || sub.stream || this.state !== "connected" || !this.rpc) return;
    if (sub.timer !== undefined) this.clock.clearTimeout(sub.timer);
    sub.timer = undefined;
    const gen = this.generation;
    sub.gotItem = false;
    sub.handlers.onOpen?.();
    if (sub.closed || gen !== this.generation || !this.rpc) return;
    const params = typeof sub.params === "function" ? (sub.params as () => unknown)() : sub.params;
    const stream = this.rpc.stream(sub.method, params, {
      onItem: (item) => {
        if (sub.closed || sub.stream !== stream) return;
        sub.gotItem = true;
        sub.failures = 0;
        sub.handlers.onItem(item);
      },
      onEnd: (error) => {
        if (sub.stream !== stream) return;
        sub.stream = undefined;
        if (sub.closed) return;
        const linkUp = gen === this.generation && this.state === "connected";
        const refused = error?.kind === "remote" && /^(unknown method|bad params)/.test(error.message);
        sub.handlers.onDown?.(error ?? new RpcError("closed", sub.method, "stream ended"), !refused);
        if (!linkUp || refused || sub.closed) return;
        sub.failures++;
        const delay = sub.gotItem ? sub.retryMs : Math.min(30_000, sub.retryMs * 2 ** (sub.failures - 1));
        sub.timer = this.clock.setTimeout(() => {
          sub.timer = undefined;
          this.startSub(sub);
        }, delay);
      },
    });
    sub.stream = stream;
  }

  private stopSub(sub: Sub): void {
    if (sub.timer !== undefined) this.clock.clearTimeout(sub.timer);
    sub.timer = undefined;
    const stream = sub.stream;
    sub.stream = undefined;
    stream?.cancel();
  }
}
