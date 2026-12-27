/**
 * RegistryRoom — one Durable Object per per-user workspace registry
 * (`reg1/{orgId}/{userId}`), the wedge-proof replacement for the Loro
 * workspace doc (docs/registry-sync.md).
 *
 * The DO is the authority: it stores CURRENT row state in its SQLite (no
 * update log, no replay, no wasm), applies pushed ops with per-field LWW
 * (registry-core.ts), bumps one monotonic `seq` per accepted batch, and
 * broadcasts merged rows to every connected socket. Cold start is a table
 * read — the 2026-07/08 wedge class (CPU-limited history replay) cannot
 * exist here by construction.
 *
 * Persistence model:
 * - `rows` — the state. Written synchronously inside the message event (write
 *   rate is index-scale: renames, status flips — never transcript traffic).
 * - `meta` — seq counter, gcFloor, per-device push attribution, backup marks.
 * - presence — memory-only by construction (15s client beats, rebroadcast).
 *
 * Cloud runners (the Worker stamps RUNNER_DEVICE_HEADER for runner bearers)
 * act as their device, not the user: every row delivery to them is filtered
 * and every op they push must be on a row they host (registry-runner.ts).
 *
 * Hibernation discipline: ZERO wall-clock timers; ping/pong rides the
 * auto-response pair; the daily alarm does tombstone GC + the R2 backup.
 */
import { applyOp, validateOp, type Op, type Row } from "./registry-core";
import { chatHost, parentOf, runnerCanSee, runnerOpRefusal, type RunnerScope } from "./registry-runner";
import { DIRECTORY_NUDGE, DeviceDirectory, parsePublish, parseSystemPublish, verifyProof, type AccountDevice } from "./account-devices";
import { approvedIds, parseLockRecord } from "./account-lock";
import { approveDevice, revokeDevice, setLock, type LockOutcome } from "./account-lock-routes";
import { ticketRoomRoute } from "./tickets";
import { readBody, readJsonBody } from "./http";
import { deletionRoomRoute } from "./deletion-mark";
import { OwnedRooms, RoomListing, parseOwnedRoom } from "./owned-rooms";
import { revokeSession } from "./workos";

/** A row that exists and isn't a tombstone. */
const isLive = (row: Row | undefined): boolean => row !== undefined && !row.deleted;
import { announceEnded, RUNNER_SIGN_IN, SessionStore, SessionWatch, socketSession, type SocketSession } from "./ended-sessions";
import { AUTH_USER_HEADER, RUNNER_ACCOUNT_HEADER, RUNNER_DEVICE_HEADER, SESSION_HEADER, apnsConfig, type Env } from "./env";
import { isDeadToken, sendApns, type ApnsEnvironment } from "./apns";
import {
  apnsPayload,
  chatForNotification,
  notificationFor,
  parsePrefs,
  type Category,
  type PushPrefs
} from "./push-notify";

const DAY_MS = 24 * 60 * 60 * 1000;
/** Tombstones older than this are purged; cursors from before the purge
 * horizon get a full resync (`gcFloor`). */
const TOMBSTONE_RETAIN_MS = 30 * DAY_MS;
/** Ops per push batch — a cascade delete of a huge space stays comfortably
 * under this; anything larger is split by the client. */
const MAX_BATCH_OPS = 500;
/** Serialized inbound frame budget. */
const MAX_FRAME_BYTES = 1_000_000;
/** A device's entry, a phone's push choices. */
const MAX_SMALL_BODY = 64 * 1024;
/** Every device of an account and its lock, from the directory. */
const MAX_DIRECTORY_BODY = 4 * 1024 * 1024;
/** An account lock change with an approval for every device. */
const MAX_LOCK_BODY = 512 * 1024;

interface SocketState {
  userId: string;
  device: string;
  /** Set once a valid hello established the session. */
  ready?: boolean;
  /** Cloud runner socket: its verified device id. Rows are filtered and
   * pushes ownership-checked for it. */
  runner?: string;
  /** The runner's account (logical Cloud device; JWT `cld`). */
  runnerAccount?: string;
  /** Asked for the account device directory's `devices` frames in its
   * hello (`watch: ["devices"]`). Never a runner. */
  devices?: boolean;
  /** The sign-in it was opened with (ended-sessions.ts). */
  session?: SocketSession;
}

/** An op a runner pushed that it does not own — skipped, not fatal. */
interface RejectedOp {
  kind: string;
  id: string;
  error: string;
}

interface WireOp extends Op {}

interface PushOutcome {
  ok: number;
  rejected: number;
  lastOkAt: number;
}

/** A phone that asked for notifications (APNs token + its choices). */
interface PushTarget {
  device: string;
  token: string;
  environment: ApnsEnvironment;
  prefs: PushPrefs;
}

/** One notification decided by a push batch. */
interface Notification {
  chatId: string;
  title: string;
  category: Category;
}

/** Recent deliveries on /stats (the only place to see them). */
interface PushLogEntry {
  at: number;
  chatId: string;
  category: Category;
  device: string;
  result: string;
}

const TOKEN_RE = /^[0-9a-fA-F]{32,512}$/;
const PUSH_LOG_MAX = 30;

export class RegistryRoom implements DurableObject {
  private readonly ctx: DurableObjectState;
  private readonly env: Env;
  /** device → last presence beat (epoch ms). Memory-only. */
  private readonly presence = new Map<string, number>();
  private readonly sessions: SessionWatch;
  private readonly listing: RoomListing;
  /** A round of [`tellWorkos`] is on its way. */
  private telling = false;

  constructor(ctx: DurableObjectState, env: Env) {
    this.ctx = ctx;
    this.env = env;
    this.sessions = new SessionWatch(ctx, env);
    this.listing = new RoomListing(ctx, env, "registry", () => [this.backupKey()]);
    ctx.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS rows (kind TEXT NOT NULL, id TEXT NOT NULL, seq INTEGER NOT NULL, deleted INTEGER NOT NULL, del_hlc TEXT, fields TEXT NOT NULL, clocks TEXT NOT NULL, PRIMARY KEY (kind, id))"
    );
    ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS rows_seq ON rows (seq)");
    ctx.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)"
    );
    // Push targets are private to this room: never rows (those broadcast to
    // every socket, sync to every device and back up to R2).
    ctx.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS push_targets (device TEXT PRIMARY KEY, token TEXT NOT NULL, environment TEXT NOT NULL, prefs TEXT NOT NULL, updated_at INTEGER NOT NULL)"
    );
    // Same protocol-level keepalive as SessionRoom — and the same caveat: a
    // pong is runtime-answered and proves nothing about this DO's health.
    // Clients judge liveness by probe frames (crates/sync/src/registry.rs).
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  private backupKey(): string {
    return `backup/registry/${this.ctx.id.toString()}/latest.json`;
  }

  // ── meta helpers ──────────────────────────────────────────────────────────

  private getMeta(key: string): string | undefined {
    const rows = [...this.ctx.storage.sql.exec("SELECT value FROM meta WHERE key = ?", key)];
    return rows[0]?.value as string | undefined;
  }

  private setMeta(key: string, value: string): void {
    this.ctx.storage.sql.exec(
      "INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
      key,
      value
    );
  }

  private seq(): number {
    return Number(this.getMeta("seq") ?? "0");
  }

  private gcFloor(): number {
    return Number(this.getMeta("gcFloor") ?? "0");
  }

  // ── row storage ───────────────────────────────────────────────────────────

  private loadRow(kind: string, id: string): Row | undefined {
    const rows = [
      ...this.ctx.storage.sql.exec(
        "SELECT seq, deleted, del_hlc, fields, clocks FROM rows WHERE kind = ? AND id = ?",
        kind,
        id
      )
    ];
    const raw = rows[0];
    if (!raw) return undefined;
    return {
      kind,
      id,
      seq: raw.seq as number,
      deleted: (raw.deleted as number) === 1,
      ...(raw.del_hlc ? { delHlc: raw.del_hlc as string } : {}),
      fields: JSON.parse(raw.fields as string) as Row["fields"],
      clocks: JSON.parse(raw.clocks as string) as Row["clocks"]
    };
  }

  private saveRow(row: Row): void {
    this.ctx.storage.sql.exec(
      "INSERT INTO rows (kind, id, seq, deleted, del_hlc, fields, clocks) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(kind, id) DO UPDATE SET seq = excluded.seq, deleted = excluded.deleted, del_hlc = excluded.del_hlc, fields = excluded.fields, clocks = excluded.clocks",
      row.kind,
      row.id,
      row.seq,
      row.deleted ? 1 : 0,
      row.delHlc ?? null,
      JSON.stringify(row.fields),
      JSON.stringify(row.clocks)
    );
  }

  /** What one reader may receive: everything for user callers, owned rows
   * (plus all devices, and the projects of the chats it hosts) for a runner. */
  private visible(rows: Row[], runner: string | undefined, _account: string | undefined): Row[] {
    if (runner === undefined) return rows;
    const scope = this.runnerScope(runner);
    return rows.filter((row) => runnerCanSee(runner, row, scope));
  }

  /** What `device` reaches beyond its own rows: the projects of the live
   * chats it hosts, and the live chats whose parent it hosts (delegates it
   * started on other machines). */
  private runnerScope(device: string): RunnerScope {
    const spaces = new Set<string>();
    const hosted = new Set<string>();
    const parents: [string, string][] = [];
    for (const raw of this.ctx.storage.sql.exec<{ id: string; fields: string }>(
      "SELECT id, fields FROM rows WHERE kind = 'chats' AND deleted = 0"
    )) {
      try {
        const fields = JSON.parse(raw.fields) as Record<string, unknown>;
        if (fields.deviceId === device) {
          hosted.add(raw.id);
          if (typeof fields.spaceId === "string") spaces.add(fields.spaceId);
        }
        if (typeof fields.parentChatId === "string") parents.push([raw.id, fields.parentChatId]);
      } catch {
        /* a malformed row names no project and no parent */
      }
    }
    const children = new Set(parents.filter(([, parent]) => hosted.has(parent)).map(([id]) => id));
    return { spaces, children };
  }

  /** The hosts of the parents of the live chats `device` hosts: the runners
   * that delegated work to it (the Worker's device-room gate). */
  private parentHosts(device: string): string[] {
    const hosts = new Set<string>();
    for (const raw of this.ctx.storage.sql.exec<{ fields: string }>(
      "SELECT fields FROM rows WHERE kind = 'chats' AND deleted = 0"
    )) {
      try {
        const fields = JSON.parse(raw.fields) as Record<string, unknown>;
        if (fields.deviceId !== device || typeof fields.parentChatId !== "string") continue;
        const host = chatHost(this.loadRow("chats", fields.parentChatId));
        if (host) hosts.add(host);
      } catch {
        /* a malformed row delegates nothing */
      }
    }
    return [...hosts];
  }

  private rowsSince(cursor: number): Row[] {
    const out: Row[] = [];
    for (const raw of this.ctx.storage.sql.exec(
      "SELECT kind, id, seq, deleted, del_hlc, fields, clocks FROM rows WHERE seq > ? ORDER BY seq",
      cursor
    )) {
      out.push({
        kind: raw.kind as string,
        id: raw.id as string,
        seq: raw.seq as number,
        deleted: (raw.deleted as number) === 1,
        ...(raw.del_hlc ? { delHlc: raw.del_hlc as string } : {}),
        fields: JSON.parse(raw.fields as string) as Row["fields"],
        clocks: JSON.parse(raw.clocks as string) as Row["clocks"]
      });
    }
    return out;
  }

  // ── HTTP surface (only reachable through the authed Worker; org membership
  //    and the per-user room name were enforced there) ──────────────────────

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    // Connection tickets live in their own instances (`tkt1/{room}`,
    // tickets.ts). Internal paths: the Worker forwards only fixed paths, so
    // neither is reachable from outside. Consuming has no user yet: the
    // ticket names it.
    if (url.pathname.startsWith("/tickets/")) {
      return (await ticketRoomRoute(this.ctx.storage.sql, request, url)) ?? json({ error: "not found" }, 404);
    }
    const asked = await this.listing.route(request, url);
    if (asked) return asked;
    const userId = request.headers.get(AUTH_USER_HEADER);
    if (!userId) return json({ error: "unauthenticated" }, 401);
    const runner = request.headers.get(RUNNER_DEVICE_HEADER) || undefined;
    const runnerAccount = runner === undefined ? undefined : request.headers.get(RUNNER_ACCOUNT_HEADER) || undefined;
    // Defense in depth (the Worker refuses these too): a runner syncs rows
    // and nothing else — no stats (push targets, push log), no APNs target
    // registration (notification titles of every chat), no operator wipe.
    // A Cloud computer's link token reads the account device directory (the
    // Worker lets only that token through, and only to read).
    const directoryRead = url.pathname === "/account-devices" && request.method === "GET";
    if (runner !== undefined && !["/ws", "/rows", "/push"].includes(url.pathname) && !directoryRead) {
      return json({ error: "forbidden" }, 403);
    }

    const ended = await this.sessions.route(request, url);
    if (ended) return ended;

    // The account device directory lives in its own instance of this class
    // (`acct1/{userId}`, account-devices.ts); `/devices-changed` is its
    // fan-out into this user's registry rooms. Neither is a Worker route.
    if (url.pathname === "/account-devices" || url.pathname.startsWith("/account-devices/")) {
      return this.directoryRoute(request, url, userId);
    }
    // The Worker names every other room of this class after its caller too.
    const refused = await this.listing.claim(userId, this.seq() === 0);
    if (refused) return refused;
    if (url.pathname === "/devices-changed" && request.method === "POST") {
      const body = (await readJsonBody(request, MAX_DIRECTORY_BODY)) as { devices?: unknown; lock?: unknown } | null | undefined;
      // Without the list, every push target would go.
      if (!Array.isArray(body?.devices)) return json({ error: "bad_request" }, 400);
      const devices = body.devices;
      // EC-3: a push target lives only as long as its directory entry, and
      // while the account lock is on, only while the lock approves it (F3-11).
      let live = new Set(
        (devices as { deviceId?: unknown; revokedAt?: unknown }[])
          .filter((d) => typeof d?.deviceId === "string" && d.revokedAt === undefined)
          .map((d) => d.deviceId as string)
      );
      const lockRecord = parseLockRecord(body.lock);
      if (lockRecord?.enabled) {
        const approved = await approvedIds(userId, lockRecord, devices as AccountDevice[]);
        live = new Set([...live].filter((id) => approved.has(id)));
      }
      for (const target of this.pushTargets()) {
        if (!live.has(target.device)) this.ctx.storage.sql.exec("DELETE FROM push_targets WHERE device = ?", target.device);
      }
      // What a registration checks too, so a revoke that lands between the
      // Worker's check and the insert can't leave a target behind.
      this.setMeta("pushAllowed", JSON.stringify([...live]));
      // The account lock record rides along (P5); hosts check it themselves.
      const lock = typeof body.lock === "object" && body.lock !== null ? { lock: body.lock } : {};
      for (const socket of this.ctx.getWebSockets()) {
        const socketState = socket.deserializeAttachment() as SocketState | null;
        if (!socketState?.ready || !socketState.devices || socketState.runner !== undefined) continue;
        send(socket, { t: "devices", devices, ...lock });
      }
      return json({ ok: true });
    }

    if (url.pathname === "/ws") {
      // A runner's device identity is the verified one, never self-declared.
      const device = runner ?? url.searchParams.get("device") ?? "";
      const pair = new WebSocketPair();
      this.ctx.acceptWebSocket(pair[1]);
      const state: SocketState = {
        userId,
        device,
        ...(runner ? { runner } : {}),
        ...(runnerAccount ? { runnerAccount } : {}),
        ...socketSession(request, device)
      };
      pair[1].serializeAttachment(state);
      this.sessions.joined();
      return new Response(null, { status: 101, webSocket: pair[0] });
    }

    if (url.pathname === "/stats" && request.method === "GET") {
      const rowCount = [...this.ctx.storage.sql.exec("SELECT COUNT(*) AS n FROM rows")][0]
        ?.n as number;
      const tombstones = [
        ...this.ctx.storage.sql.exec("SELECT COUNT(*) AS n FROM rows WHERE deleted = 1")
      ][0]?.n as number;
      return json({
        seq: this.seq(),
        gcFloor: this.gcFloor(),
        rowCount,
        tombstones,
        connectedSockets: this.ctx.getWebSockets().length,
        // The ONLY per-device attribution surface — kept from the 2026-08-05
        // incident tooling (SessionRoom's /stats pushOutcomes).
        pushOutcomes: JSON.parse(this.getMeta("pushOutcomes") ?? "{}") as Record<string, PushOutcome>,
        lastBackupSeq: Number(this.getMeta("backupSeq") ?? "0"),
        lastGcAt: Number(this.getMeta("lastGcAt") ?? "0"),
        pushTargets: this.pushTargets().map((t) => ({ device: t.device, environment: t.environment, prefs: t.prefs })),
        pushConfigured: apnsConfig(this.env) !== undefined,
        pushLog: JSON.parse(this.getMeta("pushLog") ?? "[]") as PushLogEntry[]
      });
    }

    // A phone registering (or updating) its APNs token and choices; DELETE on
    // sign-out or when the user turns notifications off.
    if (url.pathname === "/push-target") {
      const device = url.searchParams.get("device") ?? "";
      if (device === "") return json({ error: "bad_request", message: "device required" }, 400);
      if (request.method === "DELETE") {
        this.ctx.storage.sql.exec("DELETE FROM push_targets WHERE device = ?", device);
        return json({ ok: true });
      }
      if (request.method === "POST") {
        const body = (await readJsonBody(request, MAX_SMALL_BODY)) as Record<string, unknown> | null | undefined;
        if (typeof body !== "object" || body === null) return json({ error: "bad_request", message: "malformed body" }, 400);
        const allowed = this.getMeta("pushAllowed");
        if (allowed !== undefined && !(JSON.parse(allowed) as string[]).includes(device)) {
          return json({ error: "not_in_directory", message: "This phone isn’t listed on your Halterio account." }, 403);
        }
        const token = typeof body.token === "string" ? body.token : "";
        const environment = body.environment === "sandbox" ? "sandbox" : body.environment === "production" ? "production" : undefined;
        if (!TOKEN_RE.test(token) || environment === undefined) {
          return json({ error: "bad_request", message: "token and environment required" }, 400);
        }
        this.ctx.storage.sql.exec(
          "INSERT INTO push_targets (device, token, environment, prefs, updated_at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(device) DO UPDATE SET token = excluded.token, environment = excluded.environment, prefs = excluded.prefs, updated_at = excluded.updated_at",
          device,
          token,
          environment,
          JSON.stringify(parsePrefs(body.prefs)),
          Date.now()
        );
        return json({ ok: true });
      }
    }

    if (url.pathname === "/rows" && request.method === "GET") {
      // Pull over plain HTTPS: with `?since=` this is the WS hello's exact
      // delta answer (same full/gcFloor rules); without it, the original
      // full-table repair read. `?device=&beat=1` doubles as a presence
      // beat so an HTTP-only client stays visible to socket peers.
      const sinceRaw = url.searchParams.get("since");
      const sinceNum = sinceRaw === null ? NaN : Number(sinceRaw);
      const cursor = Number.isInteger(sinceNum) && sinceNum >= 0 ? sinceNum : null;
      const device = runner ?? url.searchParams.get("device") ?? "";
      if (device !== "" && url.searchParams.get("beat") === "1") {
        const at = Date.now();
        this.presence.set(device, at);
        for (const socket of this.ctx.getWebSockets()) {
          const socketState = socket.deserializeAttachment() as SocketState | null;
          if (!socketState?.ready) continue;
          send(socket, { t: "presence", device, at });
        }
      }
      const seq = this.seq();
      const gcFloor = this.gcFloor();
      const full = cursor === null || cursor < gcFloor || cursor > seq;
      return json({
        seq,
        full,
        gcFloor,
        rows: this.visible(full ? this.rowsSince(0) : this.rowsSince(cursor), runner, runnerAccount),
        presence: Object.fromEntries(this.presence)
      });
    }

    // The Worker's chat2/blob gate for runners: who hosts this chat? Only
    // reachable through the Worker, which asks the caller's own room.
    if (url.pathname === "/chat-host" && request.method === "GET") {
      const chat = url.searchParams.get("chat") ?? "";
      const row = this.loadRow("chats", chat);
      const parent = parentOf(row);
      return json({
        deviceId: chatHost(row) ?? null,
        // A delegate's parent host may reach it too (its runner started it).
        parentHost: (parent && chatHost(this.loadRow("chats", parent))) ?? null,
        // Whether the id was ever used, tombstones included: a new delegate
        // must take a fresh id, never an existing (or deleted) chat's.
        known: row !== undefined,
        // In Recently deleted (a live `trash` row, crates/proto/src/
        // session_trash.rs): its Cloud machine is kept for a restore.
        trashed: isLive(this.loadRow("trash", chat))
      });
    }

    // The Worker's device-room gate for runners: which runners delegated
    // work to this device (host the parents of the chats it hosts)?
    // Internal (CloudAccount, EC-4; never forwarded by the Worker): whether
    // a device row by this id exists, so a Cloud computer can't take one.
    if (url.pathname === "/device-listed" && request.method === "GET") {
      const device = url.searchParams.get("device") ?? "";
      const row = [...this.ctx.storage.sql.exec("SELECT 1 AS one FROM rows WHERE kind = 'devices' AND id = ? AND deleted = 0", device)][0];
      return json({ listed: row !== undefined });
    }

    if (url.pathname === "/device-parents" && request.method === "GET") {
      const device = url.searchParams.get("device") ?? "";
      return json({ hosts: this.parentHosts(device) });
    }

    if (url.pathname === "/push" && request.method === "POST") {
      // Push over plain HTTPS — the WS push's fallback twin for networks
      // where the upgrade never completes. Same validation, same atomic
      // apply, same rows broadcast to live sockets; the ack is the response
      // body. LWW clocks make replayed batches apply zero ops, so
      // at-least-once delivery (including 0-RTT/early-data replays) is safe.
      const device = runner ?? url.searchParams.get("device") ?? "";
      // Pre-read cap (the WS path gets this for free from MAX_FRAME_BYTES):
      // a legitimate batch is bounded well under this by MAX_BATCH_OPS ×
      // MAX_OP_BYTES; anything larger only burns this room's own CPU.
      const raw = await readBody(request, 2 * 1024 * 1024, null);
      if (!raw) return json({ error: "too_large" }, 413);
      let frame: Record<string, unknown>;
      try {
        frame = JSON.parse(new TextDecoder().decode(raw)) as Record<string, unknown>;
      } catch {
        return json({ error: "bad_push", message: "malformed body" }, 400);
      }
      const outcome = this.applyPushBatch(device, frame, runner);
      if (!outcome.ok) return json({ error: outcome.code, message: outcome.message }, 400);
      return json({
        batch: outcome.batch,
        seq: outcome.seq,
        applied: outcome.applied,
        ...(outcome.rejected.length > 0 ? { rejected: outcome.rejected } : {})
      });
    }

    if (url.pathname === "/reset" && request.method === "POST") {
      // Operator wipe. Recovery is automatic and lossless: every client
      // detects `state.seq < cursor` on its next hello and re-seeds the table
      // from its local rows with their ORIGINAL clocks (registry-core
      // rowToSeedOp) — the ws4 repair recipe, built in.
      this.ctx.storage.sql.exec("DELETE FROM rows");
      this.ctx.storage.sql.exec("DELETE FROM meta");
      for (const ws of this.ctx.getWebSockets()) {
        try {
          ws.close(4410, "registry reset");
        } catch {
          /* already gone */
        }
      }
      return json({ ok: true });
    }

    return json({ error: "not found" }, 404);
  }

  // ── WebSocket protocol ────────────────────────────────────────────────────

  async webSocketMessage(ws: WebSocket, message: ArrayBuffer | string): Promise<void> {
    if (typeof message !== "string") {
      ws.close(1003, "text frames only");
      return;
    }
    if (message.length > MAX_FRAME_BYTES) {
      ws.close(1009, "frame too large");
      return;
    }
    if (!this.sessions.active(ws)) return;
    let frame: Record<string, unknown>;
    try {
      frame = JSON.parse(message) as Record<string, unknown>;
    } catch {
      ws.close(1002, "bad json");
      return;
    }
    const state = ws.deserializeAttachment() as SocketState;
    switch (frame.t) {
      case "hello":
        this.handleHello(ws, state, frame);
        return;
      case "push":
        this.handlePush(ws, state, frame);
        return;
      case "presence":
        this.handlePresence(ws, state, frame);
        return;
      case "probe":
        send(ws, { t: "probe-ok", seq: this.seq() });
        return;
      default:
        send(ws, { t: "error", code: "bad_frame", message: `unknown frame: ${String(frame.t)}` });
    }
  }

  async webSocketClose(): Promise<void> {
    /* nothing buffered; rows are written synchronously on push */
  }

  async webSocketError(): Promise<void> {
    /* ditto */
  }

  // ── account device directory (account-devices.ts) ───────────────────────

  private async directoryRoute(request: Request, url: URL, userId: string): Promise<Response> {
    const directory = new DeviceDirectory(this.ctx.storage.sql);
    const signIns = new SessionStore(this.ctx.storage.sql);
    // The caller's own sign-in. One that ended reads and changes nothing more,
    // though its access token lives on for minutes: a removed device can't
    // use them to put itself back under another name.
    const signIn = request.headers.get(SESSION_HEADER);
    const sid = signIn === null || signIn === RUNNER_SIGN_IN ? "" : signIn;
    const sub = url.pathname.slice("/account-devices".length);
    this.tellWorkos(signIns);
    const deletion = await deletionRoomRoute(sub, request, {
      ctx: this.ctx,
      orgs: () => directory.orgs(),
      endSignIns: async () => {
        await this.endSignIns(directory, signIns, userId, signIns.all());
        await this.announce(directory, userId, [RUNNER_SIGN_IN]);
      }
    });
    if (deletion) return deletion;
    if (sid !== "" && signIns.ended(sid)) return json({ error: "signed_out", message: "This sign-in has ended. Sign in again." }, 401);
    const org = url.searchParams.get("org");
    if (org) directory.noteOrg(org, Date.now());
    // Internal, as the `system-` routes are: a room asks about a socket's
    // sign-in (ended-sessions.ts), or the Worker ends the caller's.
    if (sub === "/session" && request.method === "POST") {
      const body = (await readJsonBody(request, 2048)) as { sid?: unknown; device?: unknown } | undefined;
      if (typeof body?.sid !== "string") return json({ error: "bad_request" }, 400);
      const over = signIns.ended(body.sid);
      if (!over && typeof body.device === "string") this.noteSignIn(directory, signIns, body.device, body.sid);
      return json({ ended: over });
    }
    if (sub === "/end-session" && request.method === "POST") {
      const body = (await readJsonBody(request, 2048)) as { sid?: unknown } | undefined;
      if (typeof body?.sid !== "string") return json({ error: "bad_request" }, 400);
      await this.endSignIns(directory, signIns, userId, [body.sid]);
      return json({ ok: true });
    }
    // Internal too: one of this person's rooms puts itself on their list.
    if (sub === "/rooms" && request.method === "POST") {
      const room = parseOwnedRoom(await readJsonBody(request, 1024));
      if (!room) return json({ error: "bad_request" }, 400);
      new OwnedRooms(this.ctx.storage.sql).add(room);
      return json({ ok: true });
    }
    if (sub === "" && request.method === "GET") {
      if (sid !== "") this.noteSignIn(directory, signIns, url.searchParams.get("self") ?? "", sid);
      const lock = directory.lock();
      // No `lockOffer`: apps up to 0.13.0 turn the lock on when they see one.
      return json({ userId, devices: directory.list(), ...(lock ? { lock } : {}) });
    }
    if (sub === "/approve" && request.method === "POST") {
      return this.lockChange(directory, userId, request, (body) => approveDevice(directory, userId, url.searchParams.get("device") ?? "", body, Date.now()));
    }
    if (sub === "/lock" && request.method === "POST") {
      return this.lockChange(directory, userId, request, (body) => setLock(directory, userId, body, Date.now()));
    }
    if (sub === "" && request.method === "POST") {
      return this.publishDevice(directory, request, userId, false, sid === "" ? undefined : (deviceId) => signIns.note(deviceId, sid, Date.now()));
    }
    if (sub === "/system-publish" && request.method === "POST") {
      return this.publishDevice(directory, request, userId, true);
    }
    if (sub === "/revoke" && request.method === "POST") {
      const target = directory.get(url.searchParams.get("device") ?? "");
      // F3-1: a token holder can't churn through devices to flush the
      // removal facts the lock reads.
      if (target && target.revokedAt === undefined && !directory.allowChange("revoke", Date.now())) {
        return json({ error: "too_many_changes", message: "Too many changes to this account. Try again later." }, 429);
      }
      const deviceId = url.searchParams.get("device") ?? "";
      let over: string[] = [];
      const answer = await this.lockChange(directory, userId, request, async (body) => {
        const outcome = await revokeDevice(directory, userId, deviceId, body, Date.now());
        if (outcome.changed) {
          // E-04: a removed device's sign-in ends with it. The caller's own
          // does only when it signs itself out, not when it takes out an old
          // entry it once used.
          const itself = (body as { by?: unknown } | null)?.by === deviceId;
          over = signIns.sessionsOf(deviceId).filter((s) => s !== sid);
          if (itself && sid !== "") over.push(sid);
        }
        return outcome;
      });
      // After the change went out: the removed device hears why first.
      await this.endSignIns(directory, signIns, userId, over);
      return answer;
    }
    if (sub === "/system-revoke" && request.method === "POST") {
      return this.revokeDevice(directory, request, url, userId);
    }
    return json({ error: "not found" }, 404);
  }

  /** `deviceId`, while it is on the account, is signed in as `sid`. */
  private noteSignIn(directory: DeviceDirectory, signIns: SessionStore, deviceId: string, sid: string): void {
    const device = deviceId === "" ? undefined : directory.get(deviceId);
    if (device && device.revokedAt === undefined) signIns.note(deviceId, sid, Date.now());
  }

  /** End sign-ins: here, at WorkOS, and on the sockets they hold open. */
  private async endSignIns(directory: DeviceDirectory, signIns: SessionStore, userId: string, sids: readonly string[]): Promise<void> {
    const ended = signIns.end(sids, Date.now());
    if (ended.length === 0) return;
    this.tellWorkos(signIns);
    await this.announce(directory, userId, ended);
  }

  /** On the sockets of the rooms that can be named from here. */
  private async announce(directory: DeviceDirectory, userId: string, sids: readonly string[]): Promise<void> {
    const computers = directory.list().filter((d) => d.kind === "computer" || d.kind === "cloud").map((d) => d.deviceId);
    await announceEnded(this.env, userId, directory.orgs(), computers, sids);
  }

  /** Hand WorkOS the ended sign-ins it hasn't confirmed, in the background.
   * One that fails goes again the next time the directory is used. */
  private tellWorkos(signIns: SessionStore): void {
    const apiKey = this.env.WORKOS_API_KEY;
    const waiting = signIns.untold();
    if (!apiKey || waiting.length === 0 || this.telling) return;
    this.telling = true;
    this.ctx.waitUntil(
      Promise.all(waiting.map(async (sid) => (await revokeSession(apiKey, sid)) && signIns.told(sid))).finally(() => {
        this.telling = false;
      })
    );
  }

  private async publishDevice(
    directory: DeviceDirectory,
    request: Request,
    userId: string,
    system: boolean,
    signedIn?: (deviceId: string) => void
  ): Promise<Response> {
    const body = await readJsonBody(request, MAX_SMALL_BODY);
    if (body === undefined) return json({ error: "bad_request", message: "malformed body" }, 400);
    const parsed = system ? parseSystemPublish(body) : parsePublish(body);
    if (!parsed.ok) return json({ error: "bad_request", message: parsed.message }, 400);
    if (!system && !(await verifyProof(userId, parsed.value))) {
      return json({ error: "bad_proof", message: "The device's proof doesn't check out." }, 400);
    }
    // F3-1: new devices, and devices coming back, are rate-limited per
    // account; refreshing a listed one isn't.
    if (!system && directory.isAdmission(parsed.value) && !directory.allowChange("publish", Date.now())) {
      return json({ error: "too_many_changes", message: "Too many new devices on this account. Try again later." }, 429);
    }
    const outcome = directory.publish(parsed.value, Date.now());
    if (!outcome.ok) return json({ error: outcome.code, message: outcome.message }, outcome.status);
    signedIn?.(outcome.device.deviceId);
    if (outcome.changed) await this.fanOutDevices(directory, userId);
    return json({ device: outcome.device, changed: outcome.changed });
  }

  private async revokeDevice(directory: DeviceDirectory, request: Request, url: URL, userId: string): Promise<Response> {
    const deviceId = url.searchParams.get("device") ?? "";
    // An empty body names nobody.
    const body = (await readJsonBody(request, MAX_SMALL_BODY)) as { by?: unknown } | null | undefined;
    const by = typeof body?.by === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(body.by) ? body.by : undefined;
    const outcome = directory.revoke(deviceId, by, Date.now());
    if (!outcome) return json({ error: "unknown_device", message: "No such device on this account." }, 404);
    if (outcome.changed) await this.fanOutDevices(directory, userId);
    return json({ device: outcome.device, changed: outcome.changed });
  }

  /** Run one account lock change (account-lock-routes.ts) and fan it out. */
  private async lockChange(
    directory: DeviceDirectory,
    userId: string,
    request: Request,
    change: (body: unknown) => Promise<LockOutcome>
  ): Promise<Response> {
    let body: unknown = {};
    try {
      const raw = await readBody(request, MAX_LOCK_BODY);
      if (!raw) return json({ error: "too_large", message: "The request is too large." }, 413);
      const text = new TextDecoder().decode(raw);
      if (text.trim() !== "") body = JSON.parse(text);
    } catch {
      return json({ error: "bad_request", message: "malformed body" }, 400);
    }
    const outcome = await change(body);
    if (outcome.changed) await this.fanOutDevices(directory, userId);
    return json(outcome.body, outcome.status);
  }

  /** Push the whole directory to this user's registry rooms, which pass it to
   * the sockets that watch it. Best effort: a host that misses one reads the
   * directory again when it reconnects. */
  private async fanOutDevices(directory: DeviceDirectory, userId: string): Promise<void> {
    const devices: AccountDevice[] = directory.list();
    const lock = directory.lock();
    const ns = this.env.REGISTRY_ROOMS;
    const rooms = this.env.DEVICE_ROOMS;
    await Promise.allSettled([
      ...directory.orgs().map((org) =>
        ns.get(ns.idFromName(`reg1/${org}/${userId}`)).fetch("https://registry/devices-changed", {
          method: "POST",
          headers: { [AUTH_USER_HEADER]: userId, "content-type": "application/json" },
          body: JSON.stringify({ devices, ...(lock ? { lock } : {}) })
        })
      ),
      // Cloud computers aren't in the registry: their device room's nudge
      // tells them to read the directory again (cloud_computer_link.rs).
      ...devices
        .filter((d) => d.kind === "cloud" && d.revokedAt === undefined)
        .map((d) =>
          rooms.get(rooms.idFromName(`d2/${d.deviceId}`)).fetch("https://device/nudge", {
            method: "POST",
            headers: { [AUTH_USER_HEADER]: userId, "content-type": "application/json" },
            body: JSON.stringify({ chatId: DIRECTORY_NUDGE })
          })
        )
    ]);
  }

  private handleHello(ws: WebSocket, state: SocketState, frame: Record<string, unknown>): void {
    const cursor = typeof frame.cursor === "number" && frame.cursor >= 0 ? frame.cursor : null;
    if (state.runner === undefined && typeof frame.device === "string" && frame.device.length > 0) {
      state.device = frame.device;
    }
    state.ready = true;
    if (state.runner === undefined && Array.isArray(frame.watch) && frame.watch.includes("devices")) {
      state.devices = true;
    }
    ws.serializeAttachment(state);
    const seq = this.seq();
    const gcFloor = this.gcFloor();
    // A cursor from before the tombstone-GC horizon may have missed purged
    // deletes; a cursor AHEAD of the server means the server lost state (a
    // reset/wipe) — both force `full`, and the client reacts by replacing
    // (former) or re-seeding the server (latter; see registry.rs).
    const full = cursor === null || cursor < gcFloor || cursor > seq;
    const rows = this.visible(full ? this.rowsSince(0) : this.rowsSince(cursor), state.runner, state.runnerAccount);
    send(ws, {
      t: "state",
      seq,
      full,
      gcFloor,
      rows,
      presence: Object.fromEntries(this.presence)
    });
  }

  private handlePush(ws: WebSocket, state: SocketState, frame: Record<string, unknown>): void {
    if (!state.ready) {
      this.recordPush(state.device, false);
      send(ws, { t: "error", code: "bad_push", message: "hello first / malformed push" });
      return;
    }
    const outcome = this.applyPushBatch(state.device, frame, state.runner);
    if (!outcome.ok) {
      send(ws, { t: "error", code: outcome.code, message: outcome.message });
      return;
    }
    // Skipped runner ops are reported like invalid ones (error frames the
    // client logs and counts); the ack still retires the batch.
    for (const rejected of outcome.rejected.slice(0, 20)) {
      send(ws, { t: "error", code: "not_owner", message: `${rejected.kind}/${rejected.id}: ${rejected.error}` });
    }
    send(ws, {
      t: "ack",
      batch: outcome.batch,
      seq: outcome.seq,
      applied: outcome.applied,
      ...(outcome.rejected.length > 0 ? { rejected: outcome.rejected } : {})
    });
  }

  /** Validate + atomically apply one op batch and broadcast merged rows to
   * every ready socket -- shared by the WS push and the HTTP `POST /push`
   * fallback. The caller delivers the ack/error on its own transport.
   * `runner` (a Cloud device) may only touch rows it hosts: its other ops
   * are skipped and reported in `rejected`, the rest of the batch applies. */
  private applyPushBatch(
    device: string,
    frame: Record<string, unknown>,
    runner?: string
  ):
    | { ok: false; code: string; message: string }
    | { ok: true; batch: string; seq: number; applied: number; rejected: RejectedOp[] } {
    const batch = typeof frame.batch === "string" ? frame.batch : "";
    if (batch === "" || !Array.isArray(frame.ops)) {
      this.recordPush(device, false);
      return { ok: false, code: "bad_push", message: "malformed push" };
    }
    const ops = frame.ops as WireOp[];
    if (ops.length === 0 || ops.length > MAX_BATCH_OPS) {
      this.recordPush(device, false);
      return { ok: false, code: "bad_push", message: `batch of ${ops.length} ops` };
    }
    for (const op of ops) {
      const invalid = validateOp(op);
      if (invalid) {
        // Reject the WHOLE batch: batches are transactional (cascade deletes)
        // and a client that builds one bad op is a client bug to surface, not
        // to partially apply. Rejections are attributed per device on /stats.
        this.recordPush(device, false);
        return { ok: false, code: "invalid_op", message: `${op.kind}/${op.id}: ${invalid}` };
      }
    }

    // Apply atomically: DO events are single-threaded and SQLite writes in an
    // event commit together, so a mid-batch crash never persists half a batch.
    const nextSeq = this.seq() + 1;
    const touched = new Map<string, Row>();
    /** Each touched session row as it was before this batch. */
    const sessionsBefore = new Map<string, Row | undefined>();
    let applied = 0;
    const rejected: RejectedOp[] = [];
    // Children as the batch starts: a delegate the runner may manage.
    const children = runner === undefined ? undefined : this.runnerScope(runner).children;
    for (const op of ops) {
      const key = `${op.kind} ${op.id}`;
      const before = touched.get(key) ?? this.loadRow(op.kind, op.id);
      if (runner !== undefined) {
        const refusal = runnerOpRefusal(runner, before, op, children);
        if (refusal !== null) {
          rejected.push({ kind: op.kind, id: op.id, error: refusal });
          continue;
        }
      }
      if (op.kind === "sessions" && !sessionsBefore.has(op.id)) sessionsBefore.set(op.id, before);
      const { row, changed } = applyOp(before, op);
      if (!changed || row === undefined) continue;
      applied += 1;
      row.seq = nextSeq;
      touched.set(key, row);
    }
    if (applied > 0) {
      for (const row of touched.values()) this.saveRow(row);
      this.setMeta("seq", String(nextSeq));
      this.markBackupDirty();
    }
    this.recordPush(device, true);
    if (rejected.length > 0) this.recordPush(device, false);
    const seq = applied > 0 ? nextSeq : this.seq();
    if (applied > 0) {
      // Merged full rows to EVERY ready socket (sender included -- its op may
      // have lost LWW, and the merged row is the truth it must display).
      // Rows go out BEFORE the ack so the sender's authoritative state is
      // current by the time the ack retires its optimistic pending batch --
      // no between-frames flicker window.
      const rows = [...touched.values()];
      for (const socket of this.ctx.getWebSockets()) {
        const socketState = socket.deserializeAttachment() as SocketState | null;
        if (!socketState?.ready) continue;
        // A runner still gets the frame (possibly empty) so its cursor
        // advances with the room's seq.
        send(socket, { t: "rows", seq, rows: this.visible(rows, socketState.runner, socketState.runnerAccount) });
      }
      this.notifySessions(sessionsBefore, touched);
    }
    return { ok: true, batch, seq, applied, rejected };
  }

  // ── push notifications ───────────────────────────────────────────────────

  private pushTargets(): PushTarget[] {
    return [...this.ctx.storage.sql.exec("SELECT device, token, environment, prefs FROM push_targets")].map((raw) => ({
      device: raw.device as string,
      token: raw.token as string,
      environment: (raw.environment as string) === "sandbox" ? "sandbox" : "production",
      prefs: parsePrefs(JSON.parse(raw.prefs as string))
    }));
  }

  /** Session rows that changed in a batch → the desktop's notifications
   * (done / needs input / failed), sent to every registered phone after the
   * batch commits. Best effort: a failed delivery is logged, never retried. */
  private notifySessions(before: Map<string, Row | undefined>, touched: Map<string, Row>): void {
    if (before.size === 0) return;
    const now = Date.now();
    const notes: Notification[] = [];
    for (const [chatId, prev] of before) {
      const next = touched.get(`sessions ${chatId}`);
      if (!next) continue;
      const category = notificationFor(prev, next, now);
      if (category === null) continue;
      const chat = chatForNotification(touched.get(`chats ${chatId}`) ?? this.loadRow("chats", chatId));
      if (chat === null) continue;
      notes.push({ chatId, title: chat.title, category });
    }
    if (notes.length === 0) return;
    const targets = this.pushTargets();
    const config = apnsConfig(this.env);
    const log: PushLogEntry[] = [];
    const sends: Array<() => Promise<void>> = [];
    for (const note of notes) {
      for (const target of targets) {
        if (!target.prefs[note.category]) continue;
        const entry: PushLogEntry = { at: now, chatId: note.chatId, category: note.category, device: target.device, result: "pending" };
        log.push(entry);
        if (config === undefined) {
          entry.result = "not configured";
          continue;
        }
        sends.push(async () => {
          try {
            const r = await sendApns(config, target.environment, target.token, apnsPayload(note.chatId, note.title, note.category), note.chatId);
            entry.result = r.reason ? `${r.status} ${r.reason}` : String(r.status);
            if (isDeadToken(r)) {
              this.ctx.storage.sql.exec("DELETE FROM push_targets WHERE device = ? AND token = ?", target.device, target.token);
            }
          } catch (err) {
            entry.result = `error ${(err as Error).message}`;
          }
        });
      }
    }
    if (targets.length === 0) {
      for (const note of notes) log.push({ at: now, chatId: note.chatId, category: note.category, device: "", result: "no targets" });
    }
    this.appendPushLog(log);
    if (sends.length > 0) {
      this.ctx.waitUntil(
        Promise.all(sends.map((send) => send())).then(() => this.appendPushLog([], log))
      );
    }
  }

  /** Keep the last few deliveries; `updated` entries (same objects, results
   * filled in after sending) replace their pending copies. */
  private appendPushLog(entries: PushLogEntry[], updated: PushLogEntry[] = []): void {
    let log = JSON.parse(this.getMeta("pushLog") ?? "[]") as PushLogEntry[];
    for (const u of updated) {
      const i = log.findIndex((e) => e.at === u.at && e.chatId === u.chatId && e.device === u.device && e.category === u.category);
      if (i >= 0) log[i] = u;
    }
    log = [...log, ...entries].slice(-PUSH_LOG_MAX);
    this.setMeta("pushLog", JSON.stringify(log));
  }

  private handlePresence(ws: WebSocket, state: SocketState, frame: Record<string, unknown>): void {
    if (!state.ready || state.device === "") return;
    const at = typeof frame.at === "number" ? frame.at : Date.now();
    this.presence.set(state.device, at);
    for (const socket of this.ctx.getWebSockets()) {
      if (socket === ws) continue;
      const socketState = socket.deserializeAttachment() as SocketState | null;
      if (!socketState?.ready) continue;
      send(socket, { t: "presence", device: state.device, at });
    }
  }

  private recordPush(device: string, ok: boolean): void {
    const key = device === "" ? "(unknown)" : device;
    const outcomes = JSON.parse(this.getMeta("pushOutcomes") ?? "{}") as Record<string, PushOutcome>;
    const entry = outcomes[key] ?? { ok: 0, rejected: 0, lastOkAt: 0 };
    if (ok) {
      entry.ok += 1;
      entry.lastOkAt = Date.now();
    } else {
      entry.rejected += 1;
    }
    outcomes[key] = entry;
    this.setMeta("pushOutcomes", JSON.stringify(outcomes));
  }

  private markBackupDirty(): void {
    this.setMeta("backupDirty", "1");
    void this.ctx.storage.getAlarm().then((existing) => {
      if (existing === null) void this.ctx.storage.setAlarm(Date.now() + DAY_MS);
    });
  }

  /** Daily alarm: tombstone GC + nightly R2 backup of the full table. */
  async alarm(): Promise<void> {
    if (this.getMeta("backupDirty") !== "1") return; // idle: stop the chain

    // 1. Tombstone GC. Raising gcFloor to the purged rows' max seq forces a
    //    full resync for any cursor that might have missed a purged delete.
    const horizon = Date.now() - TOMBSTONE_RETAIN_MS;
    const horizonHlc = `${String(horizon).padStart(13, "0")}-`;
    let purgedMaxSeq = 0;
    for (const raw of this.ctx.storage.sql.exec(
      "SELECT seq FROM rows WHERE deleted = 1 AND del_hlc < ?",
      horizonHlc
    )) {
      purgedMaxSeq = Math.max(purgedMaxSeq, raw.seq as number);
    }
    if (purgedMaxSeq > 0) {
      this.ctx.storage.sql.exec("DELETE FROM rows WHERE deleted = 1 AND del_hlc < ?", horizonHlc);
      this.setMeta("gcFloor", String(Math.max(this.gcFloor(), purgedMaxSeq)));
      this.setMeta("lastGcAt", String(Date.now()));
    }

    // 2. Nightly R2 backup — monotonic by seq, so a wiped-and-reseeding room
    //    can never replace the last good copy with a hollow one.
    const seq = this.seq();
    if (seq > Number(this.getMeta("backupSeq") ?? "0")) {
      const rows = this.rowsSince(0);
      await this.env.BLOBS.put(
        this.backupKey(),
        JSON.stringify({ seq, at: Date.now(), rows })
      );
      this.setMeta("backupSeq", String(seq));
    }
    this.setMeta("backupDirty", "0");
  }
}

const send = (ws: WebSocket, frame: Record<string, unknown>): void => {
  try {
    ws.send(JSON.stringify(frame));
  } catch {
    /* socket already gone; hibernation API cleans it up */
  }
};

const json = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" }
  });
