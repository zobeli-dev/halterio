// The heart of the LiveBackend: sign-in state from the app server, the registry socket,
// the relay links, the choice of home engine, the workspace snapshot, and routing (which
// link carries a call for a given computer). Sessions, catalogs and Cloud sit on top of
// it (session.ts, catalog.ts, cloud.ts).
//
// Lifetime: `start()` reads the session and opens sockets; `dispose()` closes all of
// them. The stores and handles outlive both, so `start()` after `dispose()` (React
// StrictMode) picks up where the page is: every routed stream re-attaches to the new
// links.

import { EMPTY_WORKSPACE, buildWorkspace, type DevicePresence, type DeviceView, type ProjectView, type SendState, type SessionView, type WorkspaceSnapshot } from "../../model/view";
import { CAP, type Chat, type Space } from "../../model/types";
import type { AgentUseNow } from "../../model/cloud-use";
import type { HiveBug } from "../../model/hive";
import { dayOf, weekOf } from "../../model/hive-outcome";
import { HiveLocal } from "./hive-local";
import { systemClock, type Clock } from "../../protocol/clock";
import { browserDeviceKeys, type DeviceKeyProvider } from "../../protocol/device-key";
import { DlPins } from "../../protocol/dl-pins";
import { browserStorage, hlcSuffix, webDeviceId, type KeyValueStorage } from "../../protocol/ids";
import { chooseHome, LinkPool } from "../../protocol/link-pool";
import { RegistryReplica } from "../../protocol/registry-replica";
import { RegistrySocket } from "../../protocol/registry-socket";
import type { DeviceStatusAnswer, RelayLink, RelayLinkStatus, SocketFactory, Subscription } from "../../protocol/relay-link";
import { neverSent, type CallOptions } from "../../protocol/rpc";
import { createTicketSource, type TicketSource } from "../../protocol/ticket";
import { APP_HEADER, createTokenSource, TokenError, type TokenSource } from "../../protocol/token";
import { createStore, type Store } from "../../store";
import { ACTION, BackendError, userError, type AuthState, type ConnectionState, type HomeEngineState, type LinkStatus, type Org, type User } from "../backend";
import { BrowserDevice, NO_LOCK, lockLinkKey, type AccountLockView, type EdgeHttp } from "./device";
import { dialable, EngineView, mergeLacking, projectRegistry, type RegistryProjection } from "./workspace";

export interface LiveBackendOptions {
  /**
   * Skip the app server and use this token source (the test rig's dev bearer). Auth
   * reads signed in as the token's user and workspace.
   */
  tokens?: TokenSource;
  fetch?: typeof fetch;
  createSocket?: SocketFactory;
  clock?: Clock;
  storage?: KeyValueStorage;
  /** `navigator.onLine`. */
  isOnline?: () => boolean;
  /** `GET /device/{id}/status`, for a relay join that was refused. */
  deviceStatus?: (deviceId: string) => Promise<DeviceStatusAnswer>;
  /**
   * Dial a session's own computer when it is online (the default). False sends
   * everything through the home engine with `targetDeviceId`: for tests of that path.
   */
  directHostLinks?: boolean;
  /**
   * This browser's device keys (docs/design/one-connection-model.md §7). Default: its own
   * WebCrypto keys in IndexedDB; with `tokens` (tests, the rig), none unless given. Without
   * keys, links stay plaintext.
   */
  device?: DeviceKeyProvider;
  /** Single-use tickets for socket upgrades. Default: the app server's; with `tokens`, none unless given (the token goes in the URL). */
  tickets?: TicketSource;
  /**
   * `GET /api/session`, already asked for while this backend's code loaded (main.tsx). The
   * first session check uses it; later checks fetch their own.
   */
  session?: Promise<Response>;
}

/** Which link carries a call, and whether the engine behind it forwards to `target`. */
export interface Route {
  link: RelayLink;
  /** The device the link dials. */
  via: string;
  /** Set when `via` forwards: goes on the call as `targetDeviceId`. */
  target?: string;
  /** Identity of the route: changes when a stream must move. */
  key: string;
}

/**
 * `host`: only the computer itself can answer (diff, catalogs, uploads, stop).
 * `doc`: any engine that syncs the session's doc can (transcript, queue, commands).
 */
export type RouteKind = "host" | "doc";

export interface RoutedStreamSpec<T> {
  method: string;
  params: () => Record<string, unknown>;
  route: () => Route | undefined;
  onOpen?(): void;
  onItem(item: T): void;
  onDown?(error: Error, willRetry: boolean): void;
  /** There is no engine to ask right now. */
  onNoRoute?(): void;
}

export interface RoutedStream {
  /** Cancel and subscribe again at once. */
  restart(): void;
  stop(): void;
}

interface Runtime {
  epoch: number;
  tokens: TokenSource;
  replica: RegistryReplica;
  registry: RegistrySocket;
  pool: LinkPool;
  engine: EngineView;
  homeId: string | null;
  homeSubs: Subscription[];
  /** deviceId → until: a home engine whose link just failed. */
  penalized: Map<string, number>;
  tick: unknown;
  projection?: { version: number; value: RegistryProjection };
  /** This browser in the account directory, when it has keys. */
  device?: BrowserDevice;
}

const HOME_KEY = "halterio.web.homeEngine";
const HOME_PENALTY_MS = 30_000;
const FORWARD_MARGIN_MS = 5_000;
const WOKEN_MS = 60_000;

const INITIAL_CONNECTION: ConnectionState = {
  browserOnline: true,
  registry: "connecting",
  home: { deviceId: null, status: "none", choices: [], pinned: false },
  links: new Map(),
};

export class Core {
  readonly clock: Clock;
  readonly auth: Store<AuthState> = createStore<AuthState>({ status: "loading" });
  readonly connection: Store<ConnectionState> = createStore<ConnectionState>(INITIAL_CONNECTION);
  /** The account lock as this browser's device sees it (P5). */
  readonly accountLock: Store<AccountLockView> = createStore<AccountLockView>(NO_LOCK);
  readonly workspace: Store<WorkspaceSnapshot> = createStore<WorkspaceSnapshot>(EMPTY_WORKSPACE);

  /** chatId → a send from this tab the host has not adopted. Session handles write it. */
  readonly sends = new Map<string, SendState>();
  /** Sessions this tab created that no row has reported yet. */
  readonly localChats = new Map<string, Chat>();
  /**
   * The Hive as this tab last wrote it (a bug made, edited or taken out; null = out), until
   * the registry says the same: the session moves to the Hive at once, not when the row
   * comes back. Whoever writes deletes its entry when the write fails.
   */
  readonly localHive = new Map<string, HiveBug | null>();
  /**
   * The writes in `localHive` the home engine has answered. Such a write is forgotten once
   * the row shows its face and projects, whatever its purpose says: an engine older than H6
   * drops the purpose, and a lead or another device may have changed it since.
   */
  readonly localHiveReturned = new WeakSet<HiveBug>();
  /** Lines this tab put off and outcomes its hosts answered, until the rows say so. */
  readonly hiveLocal = new HiveLocal();
  /** Device ids of Cloud computers that are running, from the Cloud API. */
  cloudReady: ReadonlySet<string> = new Set();
  /** Device ids of all the account's Cloud computers, from the Cloud API: they register as plain Linux devices. */
  cloudDevices: ReadonlySet<string> = new Set();
  /** Device ids a Cloud placement (`createChat {cloud}`) answered with: Cloud computers before the list has them. */
  readonly placedCloud = new Set<string>();
  /** `use` of the last Cloud answer that had one, whichever call brought it (cloud-edge.ts, cloud.ts). */
  readonly cloudUse = createStore<AgentUseNow | undefined>(undefined);
  /** Changes to `cloudUse` the edge kept. An answer asked for before the last one still has the old numbers. */
  private cloudUseSaves = 0;

  /** Ask for something that carries `use`: the returned function takes what it said, unless a change was kept meanwhile. */
  askingCloudUse(): (use: AgentUseNow | undefined) => void {
    const asked = this.cloudUseSaves;
    return (use) => {
      if (asked === this.cloudUseSaves) this.cloudUse.set(use);
    };
  }

  cloudUseSaved(use: AgentUseNow): void {
    this.cloudUseSaves += 1;
    this.cloudUse.set(use);
  }
  /** deviceId → until: Cloud computers this tab just woke. */
  private readonly woken = new Map<string, number>();

  private readonly storage: KeyValueStorage | undefined;
  private readonly direct: boolean;
  private runtime: Runtime | undefined;
  private started = false;
  /** Bumped by start and dispose, so work from an earlier life is dropped. */
  private life = 0;
  private epochs = 0;
  private readonly routingListeners = new Set<() => void>();
  /** What routes depended on when listeners were last told. */
  private routingSignature = "";
  private recomputeTimer: unknown;
  private sessionRetry: unknown;
  /** `options.session` until the first session check takes it. */
  private earlySession: Promise<Response> | undefined;
  private unlisten: (() => void) | undefined;

  private readonly deviceKeys: DeviceKeyProvider | undefined;
  private readonly dlPins: DlPins;
  private readonly tickets: TicketSource | undefined;

  constructor(readonly options: LiveBackendOptions = {}) {
    this.clock = options.clock ?? systemClock;
    this.storage = options.storage ?? browserStorage();
    this.direct = options.directHostLinks !== false;
    this.earlySession = options.session;
    this.deviceKeys = options.device ?? (options.tokens ? undefined : browserDeviceKeys());
    this.dlPins = new DlPins(this.storage);
    this.tickets = options.tickets ?? (options.tokens ? undefined : createTicketSource({ via: "proxy", fetch: options.fetch, clock: this.clock }));
  }

  // ───────────────────────────── lifetime ─────────────────────────────

  start(): void {
    if (this.started) return;
    this.started = true;
    const life = ++this.life;
    this.listenToBrowser();
    this.updateConnection();
    if (this.options.tokens) {
      const tokens = this.options.tokens;
      tokens.get().then(
        (token) => {
          if (life !== this.life) return;
          this.auth.set({ status: "signedIn", user: token.user, org: token.org });
          this.startRuntime(tokens);
        },
        () => {
          if (life === this.life) this.auth.set({ status: "signedOut", signInAvailable: false });
        },
      );
      return;
    }
    void this.loadSession(life);
  }

  dispose(): void {
    if (!this.started) return;
    this.started = false;
    this.life++;
    this.unlisten?.();
    this.unlisten = undefined;
    if (this.sessionRetry !== undefined) this.clock.clearTimeout(this.sessionRetry);
    this.sessionRetry = undefined;
    this.stopRuntime();
  }

  private listenToBrowser(): void {
    const w = (globalThis as { window?: Window }).window;
    const d = (globalThis as { document?: Document }).document;
    if (!w || typeof w.addEventListener !== "function") return;
    const online = () => {
      this.updateConnection();
      this.reconnect();
    };
    const offline = () => this.updateConnection();
    const visible = () => {
      if (d && d.visibilityState !== "visible") return;
      this.runtime?.registry.probe();
      this.runtime?.pool.nudgeAll();
    };
    w.addEventListener("online", online);
    w.addEventListener("offline", offline);
    d?.addEventListener("visibilitychange", visible);
    this.unlisten = () => {
      w.removeEventListener("online", online);
      w.removeEventListener("offline", offline);
      d?.removeEventListener("visibilitychange", visible);
    };
  }

  private isOnline(): boolean {
    if (this.options.isOnline) return this.options.isOnline();
    const n = (globalThis as { navigator?: { onLine?: boolean } }).navigator;
    return n?.onLine !== false;
  }

  // ───────────────────────────── the app server ─────────────────────────────

  private get fetch(): typeof fetch {
    return this.options.fetch ?? globalThis.fetch.bind(globalThis);
  }

  /** A JSON call to this origin's `/api` or `/auth`. Rejects with a `BackendError` for `action`. */
  async api<T>(action: string, path: string, init: { method?: string; body?: unknown } = {}): Promise<T> {
    let response: Response;
    try {
      response = await this.fetch(path, {
        method: init.method ?? "GET",
        headers: init.body !== undefined ? { ...APP_HEADER, "content-type": "application/json" } : APP_HEADER,
        body: init.body !== undefined ? JSON.stringify(init.body) : undefined,
        credentials: "same-origin",
        cache: "no-store",
      });
    } catch (error) {
      throw new BackendError("network", action, { raw: error instanceof Error ? error.message : String(error) });
    }
    if (response.status === 204) return undefined as T;
    let body: unknown;
    try {
      body = await response.json();
    } catch {
      body = undefined;
    }
    if (response.ok) return body as T;
    const b = (typeof body === "object" && body !== null ? body : {}) as { error?: unknown; message?: unknown };
    const message = typeof b.message === "string" ? b.message : undefined;
    const raw = `HTTP ${response.status} ${typeof b.error === "string" ? b.error : ""}`.trim();
    if (response.status === 401) {
      this.signedOut(message);
      throw new BackendError("signedOut", action, { raw });
    }
    if (response.status === 502 || response.status === 504) throw new BackendError("network", action, { raw });
    if (response.status === 404) throw new BackendError("notFound", action, { raw });
    throw new BackendError(message ? "rejected" : "unknown", action, { detail: message, raw });
  }

  private async loadSession(life: number): Promise<void> {
    type SessionBody = { signedIn?: boolean; signInAvailable?: boolean; expired?: boolean; user?: User; org?: Org | null; orgs?: Org[] };
    let body: SessionBody;
    try {
      const early = this.earlySession;
      this.earlySession = undefined;
      const response = await (early ?? this.fetch("/api/session", { headers: APP_HEADER, credentials: "same-origin", cache: "no-store" }));
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      body = (await response.json()) as SessionBody;
    } catch {
      if (life !== this.life) return;
      // The app server or the edge is down: keep what is on screen and look again.
      if (this.auth.get().status === "loading") {
        this.auth.set({ status: "signedOut", signInAvailable: true, message: "Couldn’t reach Halterio’s servers. Check your internet connection." });
      }
      this.sessionRetry = this.clock.setTimeout(() => void this.loadSession(life), 5_000);
      return;
    }
    if (life !== this.life) return;
    if (body.signedIn !== true || !body.user) {
      // The device key stays when the server ends the session: it is this user's
      // (device-key.ts), reaches nothing without a signed-in session, and keeps this browser
      // approved for the next sign-in. Only Sign out deletes it.
      this.stopRuntime();
      this.auth.set({
        status: "signedOut",
        signInAvailable: body.signInAvailable !== false,
        message: body.expired ? "Your session ended. Sign in again." : landingError(),
      });
      return;
    }
    if (!body.org) {
      this.stopRuntime();
      this.auth.set({ status: "needsWorkspace", user: body.user, orgs: body.orgs ?? [] });
      return;
    }
    this.auth.set({ status: "signedIn", user: body.user, org: body.org });
    this.startRuntime(createTokenSource({ fetch: this.fetch, clock: this.clock, onSignedOut: (message) => this.signedOut(message) }));
  }

  /** The session is over (a 401 from the app server): drop every socket and show sign-in. */
  private signedOut(message?: string): void {
    if (this.options.tokens) return;
    // The device stays listed and keeps its key: signing in again as the same user makes it
    // the same device, still approved, instead of a new one the account lock has to approve.
    // Sign out (`signOut`) is what revokes and deletes it; another user signing in here gets
    // new keys (device-key.ts, WB-4).
    this.stopRuntime();
    const current = this.auth.get();
    if (current.status === "signedOut") return;
    this.auth.set({ status: "signedOut", signInAvailable: true, message: message ?? "Your session ended. Sign in again." });
  }

  signIn(opts?: { next?: string; signUp?: boolean }): void {
    const w = (globalThis as { window?: Window }).window;
    if (!w) return;
    const next = opts?.next ?? `${w.location.pathname}${w.location.search}`;
    w.location.assign(`/auth/sign-in?next=${encodeURIComponent(next)}${opts?.signUp ? "&screen=sign-up" : ""}`);
  }

  async signOut(): Promise<void> {
    // First, while the session can still call the edge: take this browser out of the
    // account, so every computer closes its sessions, and delete its keys.
    await this.runtime?.device?.revoke();
    if (!this.options.tokens) await this.api<void>(ACTION.signOut, "/auth/sign-out", { method: "POST" });
    this.stopRuntime();
    this.auth.set({ status: "signedOut", signInAvailable: !this.options.tokens });
  }

  /** The directory says this browser was removed from the account: end its session here too. */
  private async removedFromAccount(): Promise<void> {
    await this.runtime?.device?.revoke();
    if (!this.options.tokens) await this.api<void>(ACTION.signOut, "/auth/sign-out", { method: "POST" }).catch(() => undefined);
    this.stopRuntime();
    this.auth.set({ status: "signedOut", signInAvailable: !this.options.tokens, message: "This browser was removed from your account. Sign in again to use it." });
  }

  /** An edge route through the app server's proxy, or (rig) directly with the bearer. */
  private edgeHttp(tokens: TokenSource): EdgeHttp {
    return async (method, path, body) => {
      const json = body !== undefined ? JSON.stringify(body) : undefined;
      let response: Response;
      if (this.options.tokens) {
        const token = await tokens.get();
        const headers: Record<string, string> = { authorization: `Bearer ${token.accessToken}` };
        if (json !== undefined) headers["content-type"] = "application/json";
        response = await this.fetch(`${token.edgeHttp}${path}`, { method, headers, body: json });
      } else {
        const headers: Record<string, string> = { ...APP_HEADER };
        if (json !== undefined) headers["content-type"] = "application/json";
        response = await this.fetch(`/api/edge${path}`, { method, headers, body: json, credentials: "same-origin", cache: "no-store" });
      }
      if (response.status === 401) this.signedOut();
      let parsed: unknown;
      try {
        parsed = await response.json();
      } catch {
        parsed = undefined;
      }
      return { status: response.status, body: parsed };
    };
  }

  /** Whether a computer takes this browser's Direct Link through the relay: its row says
   * so now, or it ever did (WB-1: the edge serves the rows, so one can't take it back).
   * Undefined without a row. */
  private speaksDl(deviceId: string): boolean | undefined {
    const row = this.deviceView(deviceId)?.device;
    return this.dlPins.speaksDl(deviceId, row?.capabilities.includes(CAP.relayNoise) === true) || (row ? false : undefined);
  }

  async chooseWorkspace(action: string, body: { organizationId: string } | { name: string }): Promise<void> {
    if (this.options.tokens) throw new BackendError("unsupported", action);
    await this.api<{ org: Org }>(action, "/api/workspace", { method: "POST", body });
    // The old token and every row belong to the old workspace.
    this.stopRuntime();
    const life = ++this.life;
    await this.loadSession(life);
  }

  // ───────────────────────────── runtime ─────────────────────────────

  private startRuntime(tokens: TokenSource): void {
    this.stopRuntime();
    const epoch = ++this.epochs;
    const auth = this.auth.get();
    const device =
      this.deviceKeys && auth.status === "signedIn"
        ? new BrowserDevice({
            provider: this.deviceKeys,
            edge: this.edgeHttp(tokens),
            userId: auth.user.id,
            now: () => this.clock.now(),
            setTimer: (fn, ms) => this.clock.setTimeout(fn, ms),
            clearTimer: (handle) => this.clock.clearTimeout(handle),
            onRevoked: () => {
              if (this.runtime?.device === device) void this.removedFromAccount();
            },
          })
        : undefined;
    const replica = new RegistryReplica(hlcSuffix(webDeviceId(this.storage)));
    const deviceId = replica.writer.slice(0, replica.writer.lastIndexOf("-"));
    const registry = new RegistrySocket({
      replica,
      tokens,
      deviceId,
      createSocket: this.options.createSocket,
      clock: this.clock,
      isOnline: () => this.isOnline(),
      onChange: () => this.scheduleRecompute(),
      onStatus: () => this.updateConnection(),
      // A beat from a computer the app believed offline: look again now.
      onPresence: (id) => {
        const link = this.runtime?.pool.peek(id);
        if (link && (link.status === "offline" || link.status === "backoff")) link.nudge();
      },
      tickets: this.tickets,
      onDirectory: device ? (devices, lock) => device.applyDirectory(devices, lock) : undefined,
    });
    const pool = new LinkPool({
      tokens,
      createSocket: this.options.createSocket,
      clock: this.clock,
      deviceStatus: this.options.deviceStatus ?? ((id) => this.deviceStatus(id)),
      tickets: this.tickets,
      secure: device ? (id) => device.route(id, this.speaksDl(id)) : undefined,
      onSecureRefused: device ? () => void device.refresh() : undefined,
      onStatus: (id, status) => this.onLinkStatus(id, status),
      onDevices: (id, devices) => {
        const rt = this.runtime;
        if (!rt || rt.homeId !== id) return;
        rt.engine.set("devices", devices);
        this.scheduleRecompute();
      },
    });
    const runtime: Runtime = { epoch, tokens, replica, registry, pool, engine: new EngineView(), homeId: null, homeSubs: [], penalized: new Map(), tick: undefined, device };
    if (device) {
      device.state.subscribe(() => this.updateConnection());
      let linkKey = lockLinkKey(device.lock.get());
      device.lock.subscribe(() => {
        if (this.runtime?.device !== device) return;
        const view = device.lock.get();
        this.accountLock.set(view);
        // An approval (this browser's, or a computer's) changes who may connect: links
        // refused while waiting dial again now, not after their backoff (up to a minute).
        const key = lockLinkKey(view);
        if (key !== linkKey) {
          linkKey = key;
          this.runtime?.pool.nudgeAll();
        }
      });
      device.start();
    }
    this.runtime = runtime;
    const tick = () => {
      if (this.runtime !== runtime) return;
      this.recompute();
      runtime.tick = this.clock.setTimeout(tick, 1_000);
    };
    runtime.tick = this.clock.setTimeout(tick, 1_000);
    registry.start();
    this.recompute();
  }

  private stopRuntime(): void {
    const rt = this.runtime;
    if (!rt) return;
    this.runtime = undefined;
    this.clock.clearTimeout(rt.tick);
    if (this.recomputeTimer !== undefined) this.clock.clearTimeout(this.recomputeTimer);
    this.recomputeTimer = undefined;
    for (const sub of rt.homeSubs) sub.close();
    rt.device?.stop();
    this.accountLock.set(NO_LOCK);
    rt.registry.stop();
    rt.pool.dispose();
    rt.tokens.invalidate();
    this.localChats.clear();
    this.localHive.clear();
    this.hiveLocal.clear();
    this.workspace.set(EMPTY_WORKSPACE);
    this.updateConnection();
    this.routingSignature = "";
    this.fireRouting();
  }

  private async deviceStatus(deviceId: string): Promise<DeviceStatusAnswer> {
    try {
      let response: Response;
      if (this.options.tokens) {
        const token = await this.options.tokens.get();
        response = await this.fetch(`${token.edgeHttp}/device/${encodeURIComponent(deviceId)}/status`, { headers: { authorization: `Bearer ${token.accessToken}` } });
      } else {
        response = await this.fetch(`/api/edge/device/${encodeURIComponent(deviceId)}/status`, { headers: APP_HEADER, credentials: "same-origin", cache: "no-store" });
      }
      if (response.status === 403 || response.status === 404) return "forbidden";
      if (!response.ok) return "unknown";
      const body = (await response.json()) as { hostConnected?: boolean };
      return body.hostConnected === true ? "connected" : "disconnected";
    } catch {
      return "unknown";
    }
  }

  private onLinkStatus(deviceId: string, status: RelayLinkStatus): void {
    const rt = this.runtime;
    if (!rt) return;
    if (deviceId === rt.homeId && (status === "offline" || status === "backoff")) rt.penalized.set(deviceId, this.clock.now() + HOME_PENALTY_MS);
    // Routing depends on link status: recompute now, not a tick later.
    this.recompute();
  }

  reconnect(): void {
    const rt = this.runtime;
    if (!rt) {
      if (this.started && !this.options.tokens && this.auth.get().status !== "signedIn") {
        if (this.sessionRetry !== undefined) this.clock.clearTimeout(this.sessionRetry);
        void this.loadSession(this.life);
      }
      return;
    }
    rt.penalized.clear();
    rt.registry.reconnectNow();
    rt.pool.nudgeAll();
    this.recompute();
  }

  // ───────────────────────────── workspace ─────────────────────────────

  scheduleRecompute(): void {
    if (this.recomputeTimer !== undefined || !this.runtime) return;
    this.recomputeTimer = this.clock.setTimeout(() => {
      this.recomputeTimer = undefined;
      this.recompute();
    }, 0);
  }

  /** Rebuild the workspace snapshot, pick the home engine, publish what changed. */
  recompute(): void {
    const rt = this.runtime;
    if (!rt) return;
    const now = this.clock.now();

    if (!rt.projection || rt.projection.version !== rt.replica.version) {
      rt.projection = { version: rt.replica.version, value: projectRegistry(rt.replica) };
    }
    const reg = rt.projection.value;
    const engine = rt.engine;
    const gone = (kind: string) => (id: string) => rt.replica.isDeleted(kind, id);

    let chats = mergeLacking(reg.chats, engine.chats, (c) => c.id, gone("chats"));
    if (this.localChats.size > 0) {
      const have = new Set(chats.map((c) => c.id));
      for (const id of [...this.localChats.keys()]) if (have.has(id)) this.localChats.delete(id);
      if (this.localChats.size > 0) chats = [...chats, ...this.localChats.values()];
    }
    const devices = mergeLacking(reg.devices, engine.devices, (d) => d.id, gone("devices"));

    // Presence: the registry's beats, and the beat the home engine overlays on each device.
    const presence = new Map(rt.replica.presence);
    for (const d of engine.devices ?? []) {
      if (d.lastSeenAt !== undefined && d.lastSeenAt > (presence.get(d.id) ?? 0)) presence.set(d.id, d.lastSeenAt);
    }
    // What the relay itself said: a connected link is online, a host_offline bounce is not.
    const reachable = new Map<string, boolean>();
    for (const [id, status] of rt.pool.statuses()) {
      if (status === "connected") reachable.set(id, true);
      else if (status === "offline") reachable.set(id, false);
    }
    if (rt.homeId !== null && rt.pool.status(rt.homeId) === "connected") {
      for (const id of this.cloudReady) reachable.set(id, true);
      for (const [id, until] of this.woken) {
        if (until > now) reachable.set(id, true);
        else this.woken.delete(id);
      }
    }

    const next = buildWorkspace({
      devices,
      spaces: mergeLacking(reg.spaces, engine.spaces, (s) => s.id, gone("spaces")),
      chats,
      sessions: mergeLacking(reg.sessions, engine.sessions, (s) => s.chatId, gone("sessions")),
      presence,
      reachable,
      presenceWarm: rt.registry.presenceWarm(now),
      cloudDevices: this.cloudDevices,
      snoozes: reg.snoozes,
      pullRequests: reg.pullRequests,
      sends: this.sends,
      preferences: reg.preferences,
      pinnedIds: reg.pinnedIds,
      sections: reg.sections,
      hive: this.hiveLocal.overSnoozes(overlayHive(reg.hive, this.localHive, this.localHiveReturned), now),
      hiveThreads: reg.hiveThreads,
      hiveOutcomes: this.hiveLocal.overOutcomes(reg.hiveOutcomes, now),
      hiveTemplates: reg.hiveTemplates,
      sandboxes: reg.sandboxes,
      now,
      loaded: rt.replica.cursor !== null || engine.loaded,
    });
    const snapshot = stabilise(this.workspace.get(), next);
    this.workspace.set(snapshot);

    this.pickHome(rt, snapshot, now);
    this.updateConnection();
    // Recompute runs on every tick; routes only move when what they depend on moved.
    const signature = [rt.homeId ?? "", ...snapshot.devices.filter((d) => dialable(d.device)).map((d) => `${d.id}:${d.presence}:${rt.pool.status(d.id)}:${rt.pool.peek(d.id)?.recentlyFailed === true ? 1 : 0}`)].join("|");
    if (signature !== this.routingSignature) {
      this.routingSignature = signature;
      this.fireRouting();
    }
  }

  private pinnedHome(): string | null {
    try {
      return this.storage?.getItem(HOME_KEY) ?? null;
    } catch {
      return null;
    }
  }

  setHomeEngine(deviceId: string | null): void {
    try {
      if (deviceId === null) this.storage?.removeItem(HOME_KEY);
      else this.storage?.setItem(HOME_KEY, deviceId);
    } catch {
      // Not persisted; the pick still holds for this visit through `pinnedOverride`.
    }
    this.pinnedOverride = deviceId;
    this.runtime?.penalized.clear();
    this.recompute();
  }

  private pinnedOverride: string | null | undefined;

  private pickHome(rt: Runtime, ws: WorkspaceSnapshot, now: number): void {
    const candidates = ws.devices
      .filter((d) => dialable(d.device) && (d.presence === "online" || d.presence === "unknown"))
      .map((d) => ({ deviceId: d.id, presence: d.presence as "online" | "unknown", lastSeenAt: d.lastSeenAt }));
    const pinned = this.pinnedOverride !== undefined ? this.pinnedOverride : this.pinnedHome();
    const choice = chooseHome({ candidates, pinned, current: rt.homeId, penalized: rt.penalized, now });
    rt.lastChoice = choice;
    if (choice.deviceId === rt.homeId) return;
    for (const sub of rt.homeSubs) sub.close();
    rt.homeSubs = [];
    if (rt.homeId !== null) rt.pool.peek(rt.homeId)?.setKeepAlive(false);
    rt.engine.clear();
    rt.homeId = choice.deviceId;
    if (choice.deviceId === null) return;
    const link = rt.pool.get(choice.deviceId);
    link.setKeepAlive(true);
    const watch = (method: string, kind: "chats" | "sessions" | "spaces") =>
      link.subscribe(method, {}, {
        onItem: (item) => {
          if (this.runtime !== rt) return;
          rt.engine.set(kind, item);
          this.scheduleRecompute();
        },
      });
    rt.homeSubs = [watch("WatchChats", "chats"), watch("WatchSessions", "sessions"), watch("WatchSpaces", "spaces")];
  }

  private updateConnection(): void {
    const rt = this.runtime;
    const browserOnline = this.isOnline();
    let next: ConnectionState;
    if (!rt) {
      next = { ...INITIAL_CONNECTION, browserOnline, registry: browserOnline ? "connecting" : "offline" };
    } else {
      const status = rt.homeId === null ? "idle" : rt.pool.status(rt.homeId);
      const home: HomeEngineState = {
        deviceId: rt.homeId,
        status: rt.homeId === null ? "none" : status === "connected" ? "connected" : status === "offline" || status === "backoff" ? "unreachable" : "connecting",
        choices: rt.lastChoice?.choices ?? [],
        pinned: rt.lastChoice?.pinned ?? false,
      };
      next = { browserOnline, registry: browserOnline ? rt.registry.status : "offline", home, links: rt.pool.statuses() as Map<string, LinkStatus> };
      if (rt.device?.state.get().status === "unsupported") next.insecureBrowser = true;
    }
    const prev = this.connection.get();
    if (sameConnection(prev, next)) return;
    this.connection.set(next);
  }

  // ───────────────────────────── routing ─────────────────────────────

  /** Called after anything a route depends on may have changed. */
  onRouting(listener: () => void): () => void {
    this.routingListeners.add(listener);
    return () => this.routingListeners.delete(listener);
  }

  private fireRouting(): void {
    for (const listener of [...this.routingListeners]) listener();
  }

  /** This browser's device, while signed in: the account lock's actions go through it. */
  lockDevice(): BrowserDevice {
    const device = this.runtime?.device;
    if (!device) throw new Error("sign in to use account lock");
    return device;
  }

  get homeId(): string | null {
    return this.runtime?.homeId ?? null;
  }

  /** The home engine's link, when it is connected. */
  private homeRoute(): Route | undefined {
    const rt = this.runtime;
    if (!rt || rt.homeId === null) return undefined;
    return { link: rt.pool.get(rt.homeId), via: rt.homeId, key: `${rt.epoch}|${rt.homeId}|` };
  }

  deviceView(deviceId: string): DeviceView | undefined {
    return this.workspace.get().deviceById.get(deviceId);
  }

  presenceOf(deviceId: string): DevicePresence {
    return this.deviceView(deviceId)?.presence ?? (deviceId.startsWith("cloud-") ? "asleep" : "unknown");
  }

  deviceName(deviceId: string | undefined): string | undefined {
    return deviceId === undefined ? undefined : this.deviceView(deviceId)?.name;
  }

  /** The link that can carry a call for `deviceId`, or undefined when no engine can. */
  routeTo(deviceId: string, kind: RouteKind): Route | undefined {
    const rt = this.runtime;
    if (!rt) return undefined;
    const home = rt.homeId;
    if (deviceId === home) return this.homeRoute();
    const view = this.deviceView(deviceId);
    const canDial = dialable(view?.device);
    if (canDial && this.direct) {
      const status = rt.pool.status(deviceId);
      const presence = view?.presence;
      // Straight to the device when its link works, or when it has not been tried yet. Not
      // while it keeps failing: every presence beat would move the session's streams to it
      // and back (each move a full transcript reload).
      const fresh = (status === "idle" || status === "connecting") && rt.pool.peek(deviceId)?.recentlyFailed !== true;
      if (status === "connected" || ((presence === "online" || presence === "unknown") && fresh)) {
        return { link: rt.pool.get(deviceId), via: deviceId, key: `${rt.epoch}|${deviceId}|` };
      }
    }
    if (home === null) return undefined;
    const link = rt.pool.get(home);
    // The home engine syncs the doc of a session on another account device.
    if (kind === "doc" && canDial) return { link, via: home, key: `${rt.epoch}|${home}|` };
    // Only the host can answer and it is offline: do not make the home engine dial it.
    if (canDial && view?.presence === "offline") return undefined;
    return { link, via: home, target: deviceId, key: `${rt.epoch}|${home}|${deviceId}` };
  }

  /** Why there is no route, as the error to reject with. */
  noRoute(action: string, deviceId?: string): BackendError {
    if (this.auth.get().status !== "signedIn") return new BackendError("signedOut", action);
    const rt = this.runtime;
    if (!rt || rt.homeId === null) {
      // The host is the only computer and it is not there.
      if (deviceId !== undefined && this.deviceView(deviceId) && this.workspace.get().devices.filter((d) => dialable(d.device)).length <= 1 && this.presenceOf(deviceId) === "offline") {
        return new BackendError("deviceOffline", action, { deviceName: this.deviceName(deviceId) });
      }
      return new BackendError("noComputer", action);
    }
    return new BackendError("deviceOffline", action, { deviceName: this.deviceName(deviceId) });
  }

  /** One call over a route. Rejects with a `BackendError` for `action`. */
  async callRoute<T>(route: Route, action: string, method: string, params: Record<string, unknown> = {}, options: CallOptions = {}): Promise<T> {
    const timeoutMs = (options.timeoutMs ?? 30_000) + (route.target !== undefined ? FORWARD_MARGIN_MS : 0);
    try {
      return await route.link.call<T>(method, route.target !== undefined ? { ...params, targetDeviceId: route.target } : params, { timeoutMs });
    } catch (error) {
      const e = this.toError(action, error, route.target ?? route.via);
      e.notSent = neverSent(error);
      throw e;
    }
  }

  /** A call only `deviceId` can answer. */
  hostCall<T>(deviceId: string, action: string, method: string, params: Record<string, unknown> = {}, options: CallOptions = {}): Promise<T> {
    const route = this.routeTo(deviceId, "host");
    if (!route) return Promise.reject(this.noRoute(action, deviceId));
    return this.callRoute<T>(route, action, method, params, options);
  }

  /** A call for the home engine (`Mutate`, Cloud, forwarding). */
  homeCall<T>(action: string, method: string, params: Record<string, unknown> = {}, options: CallOptions = {}): Promise<T> {
    const route = this.homeRoute();
    if (!route) return Promise.reject(this.noRoute(action));
    return this.callRoute<T>(route, action, method, params, options);
  }

  mutate<T = { ok: true }>(action: string, op: Record<string, unknown>, options: CallOptions = {}): Promise<T> {
    return this.homeCall<T>(action, "Mutate", op, options);
  }

  toError(action: string, cause: unknown, deviceId?: string): BackendError {
    if (cause instanceof TokenError && cause.code === "signedOut") return new BackendError("signedOut", action, { raw: cause.message });
    const view = deviceId === undefined ? undefined : this.deviceView(deviceId);
    return userError(action, cause, { deviceName: view?.name, deviceVersion: view?.device.version });
  }

  /** A stream that follows its route: it moves when the route changes and survives reconnects. */
  stream<T>(spec: RoutedStreamSpec<T>): RoutedStream {
    let key: string | undefined;
    let sub: Subscription | undefined;
    let stopped = false;
    const sync = () => {
      if (stopped) return;
      const route = spec.route();
      const nextKey = route?.key ?? "";
      if (nextKey === key) return;
      key = nextKey;
      sub?.close();
      sub = undefined;
      if (!route) {
        spec.onNoRoute?.();
        return;
      }
      const target = route.target;
      sub = route.link.subscribe<T>(spec.method, () => (target !== undefined ? { ...spec.params(), targetDeviceId: target } : spec.params()), {
        onOpen: spec.onOpen,
        onItem: (item) => {
          if (!stopped) spec.onItem(item);
        },
        onDown: (error, willRetry) => {
          if (!stopped) spec.onDown?.(error, willRetry);
        },
      });
    };
    const unlisten = this.onRouting(sync);
    // `route()` may ask where a session is. Only the home engine reports one on a paired
    // Cloud computer, and its row can come after routing settled (a reload of its page).
    const unfollow = this.workspace.subscribe(sync);
    sync();
    return {
      restart: () => sub?.restart(),
      stop: () => {
        stopped = true;
        unlisten();
        unfollow();
        sub?.close();
        sub = undefined;
      },
    };
  }

  // ───────────────────────────── local overlays ─────────────────────────────

  setSend(chatId: string, state: SendState | undefined): void {
    if (this.sends.get(chatId) === state) return;
    if (state === undefined) this.sends.delete(chatId);
    else this.sends.set(chatId, state);
    this.recomputeLocal();
  }

  /** Rebuild after a change to `sends` or `localChats`, also with no runtime (nothing to show then). */
  recomputeLocal(): void {
    if (this.runtime) this.recompute();
  }

  // ───────────────────────────── direct registry writes ─────────────────────────────

  /** `chats.lastSeenAt`: works with no computer online and never wakes anything. False when the registry has no such row. */
  markSeenDirect(chatId: string, at: number): boolean {
    const rt = this.runtime;
    if (!rt || !rt.replica.get("chats", chatId)) return false;
    if (rt.replica.markChatSeen(chatId, at, this.clock.now())) {
      rt.registry.flush();
      this.scheduleRecompute();
    }
    return true;
  }

  /** `chats.archived` as a direct op. False when the registry has no such row. */
  setArchivedDirect(chatId: string, archived: boolean): boolean {
    const rt = this.runtime;
    if (!rt || !rt.replica.get("chats", chatId)) return false;
    if (rt.replica.setChatArchived(chatId, archived, this.clock.now())) {
      rt.registry.flush();
      this.scheduleRecompute();
    }
    return true;
  }

  get registryConnected(): boolean {
    return this.runtime?.registry.connected === true;
  }

  /** Between `start()` and `dispose()`. Timers of an earlier life check this and stop. */
  get running(): boolean {
    return this.started;
  }

  /** The agent list a connected link's readiness probe returned for its device. */
  linkHarnesses(deviceId: string): unknown[] | undefined {
    const link = this.runtime?.pool.peek(deviceId);
    return link && link.status === "connected" ? link.harnesses : undefined;
  }

  /** The route belongs to the sockets of this moment (not to an earlier sign-in or `start()`). */
  isCurrent(route: Route): boolean {
    return this.runtime !== undefined && route.key.startsWith(`${this.runtime.epoch}|`);
  }

  /** A Cloud computer just answered through the home engine: it is online until its beats say otherwise. */
  noteReachable(deviceId: string): void {
    this.woken.set(deviceId, this.clock.now() + WOKEN_MS);
    this.recomputeLocal();
  }

  /** Every project folder the workspace knows, across devices. */
  spaces(): Space[] {
    return this.workspace.get().projects.flatMap((p) => p.spaces);
  }

  /**
   * A call any engine that syncs the session's doc can answer (`QueueCommand`,
   * `QueueMessage`, queue edits). Tries the route of the moment; when that engine turns
   * out to be unreachable and another route exists, tries that one once — but only when
   * the first attempt never left this browser. A command that was on the wire when the
   * connection dropped may have been taken, and the engine dedupes by its own command
   * id, so sending it again would run the prompt twice.
   */
  async docCall<T>(deviceId: string, action: string, method: string, params: Record<string, unknown> = {}, options: CallOptions = {}): Promise<{ value: T; route: Route }> {
    const first = this.routeTo(deviceId, "doc");
    if (!first) throw this.noRoute(action, deviceId);
    try {
      return { value: await this.callRoute<T>(first, action, method, params, options), route: first };
    } catch (error) {
      const e = error as BackendError;
      if (!e.notSent) throw e;
      this.recompute();
      const second = this.routeTo(deviceId, "doc");
      if (!second || second.key === first.key) throw e;
      return { value: await this.callRoute<T>(second, action, method, params, options), route: second };
    }
  }
}

interface Runtime {
  lastChoice?: { choices: string[]; pinned: boolean };
}

// ───────────────────────────── helpers ─────────────────────────────

/** The line for `/?error=…` after a failed sign-in; removes the parameter from the address bar. */
function landingError(): string | undefined {
  const w = (globalThis as { window?: Window }).window;
  if (!w || !w.location) return undefined;
  let code: string | null;
  try {
    const url = new URL(w.location.href);
    code = url.searchParams.get("error");
    if (code === null) return undefined;
    url.searchParams.delete("error");
    w.history?.replaceState(w.history.state, "", `${url.pathname}${url.search}${url.hash}`);
  } catch {
    return undefined;
  }
  switch (code) {
    case "expired":
      return "Signing in took too long. Try again.";
    case "denied":
      return "Sign-in was cancelled.";
    case "unavailable":
      return "Sign-in isn’t set up on this server.";
    default:
      return "Couldn’t sign in. Try again.";
  }
}

function sameConnection(a: ConnectionState, b: ConnectionState): boolean {
  if (a.browserOnline !== b.browserOnline || a.registry !== b.registry || a.insecureBrowser !== b.insecureBrowser) return false;
  if (a.home.deviceId !== b.home.deviceId || a.home.status !== b.home.status || a.home.pinned !== b.home.pinned) return false;
  if (a.home.choices.length !== b.home.choices.length || a.home.choices.some((c, i) => c !== b.home.choices[i])) return false;
  if (a.links.size !== b.links.size) return false;
  for (const [id, status] of a.links) if (b.links.get(id) !== status) return false;
  return true;
}

function sameFlat(a: object, b: object, deep: readonly string[] = []): boolean {
  const ka = Object.keys(a);
  if (ka.length !== Object.keys(b).length) return false;
  for (const k of ka) {
    const x = (a as Record<string, unknown>)[k];
    const y = (b as Record<string, unknown>)[k];
    if (Object.is(x, y)) continue;
    if (deep.includes(k) && JSON.stringify(x) === JSON.stringify(y)) continue;
    return false;
  }
  return true;
}

function reuse<T extends object>(prev: readonly T[], next: readonly T[], idOf: (value: T) => string, deep: readonly string[]): { list: T[]; same: boolean } {
  const byId = new Map(prev.map((v) => [idOf(v), v]));
  let same = prev.length === next.length;
  const list = next.map((value, i) => {
    const old = byId.get(idOf(value));
    const kept = old && sameFlat(old, value, deep) ? old : value;
    if (kept !== prev[i]) same = false;
    return kept;
  });
  return { list, same };
}

/**
 * The registry's bugs with this tab's own writes on top. A write the registry already
 * shows is forgotten, so a later change from another device wins. The purpose counts only
 * until the write has returned (`returned`): after that the face and projects say it landed,
 * and the row's purpose is the one that stands.
 */
export function overlayHive(rows: readonly HiveBug[], local: Map<string, HiveBug | null>, returned?: WeakSet<HiveBug>): readonly HiveBug[] {
  if (local.size === 0) return rows;
  let out = [...rows];
  for (const [id, want] of [...local]) {
    const have = out.find((b) => b.sessionId === id);
    const landed =
      want === null
        ? have === undefined
        : have !== undefined &&
          have.species === want.species &&
          have.hue === want.hue &&
          (have.purpose === want.purpose || returned?.has(want) === true) &&
          JSON.stringify([have.spaceIds, have.githubRepos]) === JSON.stringify([want.spaceIds, want.githubRepos]);
    if (landed) {
      local.delete(id);
      continue;
    }
    out = out.filter((b) => b.sessionId !== id);
    // An edit keeps the day the bug joined, and what only its host or other ops write
    // (needs, pause, pull request news): this tab's write is the face, its colour, projects and purpose.
    if (want !== null) {
      if (!have) out.push(want);
      else {
        const { purpose: _purpose, hue: _hue, ...rest } = have;
        out.push({
          ...rest,
          species: want.species,
          spaceIds: want.spaceIds,
          githubRepos: want.githubRepos,
          ...(want.hue !== undefined ? { hue: want.hue } : {}),
          ...(want.purpose !== undefined ? { purpose: want.purpose } : {}),
        });
      }
    }
  }
  return out;
}

/**
 * Keep the identity of everything a rebuild did not change, and of the whole snapshot
 * when nothing did, so the store emits (and rows re-render) only on change.
 */
export function stabilise(prev: WorkspaceSnapshot, next: WorkspaceSnapshot): WorkspaceSnapshot {
  const sessions = reuse<SessionView>(prev.sessions, next.sessions, (s) => s.id, ["sideChats", "pullRequestLinks", "bug", "sandbox"]);
  const allDevices = reuse<DeviceView>([...prev.deviceById.values()], [...next.deviceById.values()], (d) => d.id, []);
  const projects = reuse<ProjectView>(prev.projects, next.projects, (p) => p.key, ["spaces"]);
  const rest =
    prev.loaded === next.loaded &&
    JSON.stringify(prev.preferences) === JSON.stringify(next.preferences) &&
    JSON.stringify(prev.pinnedIds) === JSON.stringify(next.pinnedIds) &&
    JSON.stringify(prev.sections) === JSON.stringify(next.sections) &&
    JSON.stringify(prev.hive) === JSON.stringify(next.hive) &&
    JSON.stringify(prev.hiveThreads) === JSON.stringify(next.hiveThreads) &&
    JSON.stringify(prev.hiveOutcomes) === JSON.stringify(next.hiveOutcomes) &&
    JSON.stringify(prev.hiveTemplates) === JSON.stringify(next.hiveTemplates) &&
    // A new week clears an outcome's count of turns: what it asks for changes with the day alone.
    (next.hiveOutcomes.length === 0 || weekOf(dayOf(prev.now)) === weekOf(dayOf(next.now)));
  if (sessions.same && allDevices.same && projects.same && rest) return prev;
  const deviceById = new Map(allDevices.list.map((d) => [d.id, d]));
  return {
    ...next,
    sessions: sessions.list,
    byId: new Map(sessions.list.map((s) => [s.id, s])),
    devices: next.devices.map((d) => deviceById.get(d.id) ?? d),
    deviceById,
    projects: projects.list,
    preferences: rest ? prev.preferences : next.preferences,
    pinnedIds: rest ? prev.pinnedIds : next.pinnedIds,
    sections: rest ? prev.sections : next.sections,
    hive: rest ? prev.hive : next.hive,
    hiveThreads: rest ? prev.hiveThreads : next.hiveThreads,
    hiveOutcomes: rest ? prev.hiveOutcomes : next.hiveOutcomes,
    hiveTemplates: rest ? prev.hiveTemplates : next.hiveTemplates,
  };
}
