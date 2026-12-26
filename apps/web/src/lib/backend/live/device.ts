// This browser as a device of the account (docs/design/one-connection-model.md §3, §7).
//
// - **Its keys** come from device-key.ts: non-extractable WebCrypto keys in IndexedDB,
//   made at the first sign-in in this browser.
// - **Publishing.** Signed in, it lists itself in the account device directory
//   (`POST /account/devices`, kind `browser`, with the proof the edge checks), unless the
//   directory already lists it as it would. Computers mirror it with a browser's default
//   scopes: observe, drive, review and workspace; terminal, admin and Cloud are allowed
//   per computer in Settings → Remote access.
// - **The directory** gives it each computer's Direct Link key, for `dl` links
//   (relay-link.ts). It is read at start, when the registry room says it changed (its
//   `devices` frames), and again when a computer turns this browser down, at most every
//   10 s.
// - **Sign-out** revokes its entry (`POST /account/devices/{id}/revoke`, signed by its own
//   key, P5), so every computer closes its sessions, and deletes its keys. A browser whose
//   entry was revoked elsewhere is signed out: signing in again makes a new key.
// - **Account lock** (P5, account-lock.ts). While the lock record its pin holds is on (and
//   signed by a device the directory lists), the browser dials only computers the approval
//   chain approves, and `lock` says whether this browser waits for an approval (with its join
//   code) or, approved, which devices wait for one; `approve`, `deny` and `recover` sign
//   and post. A new account's first device turns the lock on (`enable`, the recovery code
//   shown once); an older account is asked once, on a device that can act on it
//   (`lockOfferTo`, F3-5; `decline` for not now, signed).
// - **Its pin** (lock-pin.ts, F3-4): the browser keeps the lock record it took and the
//   devices it saw while the lock was off, in localStorage per user. A lock turned on by a
//   device it didn't see isn't taken: it keeps working as before and `lock.confirm` shows
//   "Account lock was turned on from …" with Accept (`acceptLock`).
// - **Whose keys.** The stored keys belong to the user who made them: another user signing
//   in here gets new ones (device-key.ts, WB-4). A server-reported end of the session (a 401,
//   the cookie's expiry) keeps them: the same user signing in again is the same device, still
//   approved, not a new one the account lock asks about. Only Sign out revokes and forgets.
// - **A browser without WebCrypto X25519 or Ed25519** is `unsupported`: links to
//   computers that speak Direct Link refuse with `insecure_browser` instead of going
//   plaintext.

import { createStore, type ReadableStore } from "../../store";
import { b64url, fromB64url, InsecureBrowserError, publishBody, thisBrowserName, type DeviceKeyProvider, type DeviceKeys } from "../../protocol/device-key";
import {
  KEYS_CHANGED,
  RECOVERY_APPROVER,
  approvalMessage,
  approvedIds,
  declineMessage,
  joinCode,
  lockMessage,
  lockSigned,
  parseRecoveryCode,
  recoveryKey,
  revocationMessage,
  type Approval,
  type ChainEntry,
  type LockRecord,
} from "../../protocol/account-lock";
import type { SecureRoute } from "../../protocol/relay-link";
import { CLOUD_DEVICE_PREFIX } from "../../model/view";
import { EMPTY_PIN, applyPin, confirmPin, parsePin, type LockPin } from "../../protocol/lock-pin";

/** How often a failing directory read or publish is tried again. */
const RETRY_MS = 15_000;
/** Directory reads on demand (a computer turned this browser down) are at most this often. */
const REFRESH_FLOOR_MS = 10_000;
/** A link waits at most this long for the keys and the first directory read. */
const READY_WAIT_MS = 10_000;

export type DeviceState =
  | { status: "loading" }
  /** Listed in the directory as `deviceId`. */
  | { status: "ready"; deviceId: string }
  /** This browser can't hold a key WebCrypto keeps: no secure connections. */
  | { status: "unsupported" }
  /** The directory couldn't be read or written; tried again. */
  | { status: "failed"; deviceId?: string; message: string };

export interface DirectoryEntry {
  deviceId: string;
  kind: string;
  publicKey: Uint8Array;
  revoked: boolean;
  name: string;
  platform: string;
  /** When it joined (epoch ms). */
  addedAt?: number;
  /** The entry as the approval chain reads it. */
  chain: ChainEntry;
}

/** A device waiting to join the account. */
export interface PendingDevice {
  deviceId: string;
  name: string;
  kind: string;
  platform: string;
  joinCode: string;
}

/** An approved device that can approve others (not a Cloud computer: it signs nothing). */
export interface ApproverDevice {
  deviceId: string;
  name: string;
  kind: string;
  platform: string;
}

/** A device the account lists (not removed), for Settings → Account. */
export interface AccountDevice {
  deviceId: string;
  name: string;
  /** `computer`, `phone`, `browser` or `cloud`. */
  kind: string;
  platform: string;
  /** This browser. */
  self: boolean;
  /** The approval chain approves it. Only meaningful while the lock is on (`true` when off). */
  approved: boolean;
}

/** The account lock as this browser sees it. */
export interface AccountLockView {
  enabled: boolean;
  /** This browser is approved (while `enabled`). */
  approved: boolean;
  /** This browser's join code, while it's listed. */
  joinCode?: string;
  /** Devices waiting for an approval (shown while this browser is approved). */
  pending: PendingDevice[];
  /** The lock prompt is due: `new` (turn it on) or `existing` (ask once). */
  offer?: "new" | "existing";
  hasRecoveryCode: boolean;
  /** While on: the other approved devices that can approve one, so a waiting browser
   * can say where to go. */
  approvers?: ApproverDevice[];
  /** Every device the directory lists and hasn’t removed, this browser among them. */
  devices?: AccountDevice[];
  /** The account lists a lock this browser holds back until the person accepts it (F3-4). */
  confirm?: LockConfirm;
}

/** "Account lock was turned on from …" (the desktop's copy, "this browser"). */
export interface LockConfirm {
  sig: string;
  title: string;
  body: string;
}

/** What changes who may connect to whom: links refused a minute ago may connect now. */
export const lockLinkKey = (v: AccountLockView): string =>
  JSON.stringify([v.enabled, v.approved, (v.approvers ?? []).map((d) => d.deviceId).sort()]);

export const NO_LOCK: AccountLockView = { enabled: false, approved: false, pending: [], hasRecoveryCode: false };

/** An edge HTTP call: status and parsed body. Through the app server's proxy, or (rig) direct. */
export type EdgeHttp = (method: "GET" | "POST", path: string, body?: unknown) => Promise<{ status: number; body: unknown }>;

export interface BrowserDeviceOptions {
  provider: DeviceKeyProvider;
  edge: EdgeHttp;
  userId: string;
  name?: string;
  now?: () => number;
  setTimer?: (fn: () => void, ms: number) => unknown;
  clearTimer?: (handle: unknown) => void;
  /** The directory says this browser was removed from the account. */
  onRevoked?: () => void;
  /** Where the account lock pin is kept (F3-4); localStorage per user by default. */
  pinStorage?: { load(): string | null; save(text: string): void };
}

/** localStorage for the pin, quietly nothing where storage is off. */
const localPinStorage = (userId: string): { load(): string | null; save(text: string): void } => {
  const key = `halterio.accountLockPin.${userId}`;
  return {
    load: () => {
      try {
        return globalThis.localStorage?.getItem(key) ?? null;
      } catch {
        return null;
      }
    },
    save: (text) => {
      try {
        globalThis.localStorage?.setItem(key, text);
      } catch {
        /* the pin lasts this tab only */
      }
    },
  };
};

const joinNames = (names: readonly string[]): string =>
  names.length <= 1 ? (names[0] ?? "") : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;

/** The card for a lock this browser holds back (crates/ui account_lock.rs `confirm_copy`). */
export function confirmCopy(by: DirectoryEntry, approves: readonly string[], nameClash: boolean): { title: string; body: string } {
  const name = by.name.trim() || "a device";
  const quoted = `“${name}”`;
  const kind = by.kind === "phone" ? "phone" : by.kind === "browser" ? "browser" : by.kind === "cloud" ? "Cloud computer" : "computer";
  const code = joinCode(by.chain);
  const joined =
    by.addedAt !== undefined
      ? ` ${quoted} joined your account on ${new Date(by.addedAt).toLocaleDateString("en-US", { year: "numeric", month: "long", day: "numeric" })}, code ${code}.`
      : ` Its code is ${code}.`;
  const clash = nameClash ? ` Another of your devices is also called ${quoted}, so the name alone doesn’t say which one this is.` : "";
  const list =
    approves.length === 0 ? "" : approves.length <= 4 ? ` It approves ${joinNames(approves)}.` : ` It approves ${approves.slice(0, 3).join(", ")} and ${approves.length - 3} more.`;
  return {
    title: `Account lock was turned on from ${quoted}`,
    body:
      `This browser didn’t know ${quoted} (${kind}) before, so it keeps working as without the lock until you accept it.` +
      `${joined}${clash} Accept only if you turned it on there.${list} If you didn’t, leave it, and remove ${quoted} from your account on a device you trust.`,
  };
}

export function parseDirectory(devices: unknown): Map<string, DirectoryEntry> {
  const out = new Map<string, DirectoryEntry>();
  if (!Array.isArray(devices)) return out;
  for (const d of devices) {
    if (typeof d !== "object" || d === null) continue;
    const e = d as Record<string, unknown>;
    if (typeof e.deviceId !== "string" || typeof e.kind !== "string" || typeof e.publicKey !== "string") continue;
    const key = fromB64url(e.publicKey);
    if (!key || key.length !== 32) continue;
    const revoked = e.revokedAt !== undefined && e.revokedAt !== null;
    const approvedBy = parseApproval(e.approvedBy);
    const chain: ChainEntry = {
      deviceId: e.deviceId,
      kind: e.kind,
      publicKey: e.publicKey,
      ...(typeof e.signingKey === "string" ? { signingKey: e.signingKey } : {}),
      ...(typeof e.admission === "number" ? { admission: e.admission } : {}),
      ...(approvedBy ? { approvedBy } : {}),
      revoked,
    };
    out.set(e.deviceId, {
      deviceId: e.deviceId,
      kind: e.kind,
      publicKey: key,
      revoked,
      name: typeof e.name === "string" ? e.name : "",
      platform: typeof e.platform === "string" ? e.platform : "",
      ...(typeof e.addedAt === "number" ? { addedAt: e.addedAt } : {}),
      chain,
    });
  }
  return out;
}

function parseApproval(v: unknown): Approval | undefined {
  const a = v as Partial<Approval> | null | undefined;
  return a && typeof a.deviceId === "string" && typeof a.generation === "number" && typeof a.sig === "string" ? { deviceId: a.deviceId, generation: a.generation, sig: a.sig } : undefined;
}

function parseLock(v: unknown): LockRecord | undefined {
  const r = v as Partial<LockRecord> | null | undefined;
  if (!r || typeof r.enabled !== "boolean" || typeof r.generation !== "number" || typeof r.seq !== "number") return undefined;
  if (typeof r.rootDeviceId !== "string" || typeof r.by !== "string" || typeof r.sig !== "string") return undefined;
  return { enabled: r.enabled, generation: r.generation, seq: r.seq, rootDeviceId: r.rootDeviceId, ...(typeof r.recoveryKey === "string" ? { recoveryKey: r.recoveryKey } : {}), by: r.by, sig: r.sig };
}

/** 24 Crockford base32 characters from 15 random bytes (account_lock.rs `RecoveryCode::generate`). */
function newRecoveryCode(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(15));
  let bits = 0n;
  for (const b of bytes) bits = (bits << 8n) | BigInt(b);
  let out = "";
  for (let i = 23; i >= 0; i--) out += "0123456789ABCDEFGHJKMNPQRSTVWXYZ"[Number((bits >> BigInt(i * 5)) & 31n)];
  return out;
}

export class BrowserDevice {
  readonly state: ReadableStore<DeviceState>;
  /** The account lock as this browser sees it. */
  readonly lock: ReadableStore<AccountLockView>;
  private readonly store = createStore<DeviceState>({ status: "loading" });
  private readonly lockStore = createStore<AccountLockView>(NO_LOCK, { equals: (a, b) => JSON.stringify(a) === JSON.stringify(b) });
  /** The lock record the directory lists (taken or not). */
  private lockRecord: LockRecord | undefined;
  private lockOffer: "new" | "existing" | undefined;
  /** The devices that can act on the lock prompt (F3-5); undefined from an older edge. */
  private lockOfferTo: string[] | undefined;
  /** This browser's pin (F3-4). */
  private pin: LockPin = EMPTY_PIN;
  private readonly pinStorage: { load(): string | null; save(text: string): void };
  /** The directory's record while the pin holds it back. */
  private held: LockRecord | undefined;
  /** While the lock is on: the ids the chain approves (fail closed until computed). */
  private approved: Set<string> | undefined;
  private lockGeneration = 0;
  /** The last chain computation: links wait for it, so none dials on a stale view. */
  private lockComputed: Promise<void> = Promise.resolve();
  private keys: DeviceKeys | undefined;
  private directory = new Map<string, DirectoryEntry>();
  private ready: Promise<void>;
  private markReady!: () => void;
  private lastRead = 0;
  private reading: Promise<void> | undefined;
  private retry: unknown;
  private stopped = false;
  private readonly now: () => number;

  constructor(private readonly options: BrowserDeviceOptions) {
    this.state = this.store;
    this.lock = this.lockStore;
    this.now = options.now ?? Date.now;
    this.ready = new Promise((resolve) => (this.markReady = resolve));
    this.pinStorage = options.pinStorage ?? localPinStorage(options.userId);
    this.pin = parsePin(this.pinStorage.load());
  }

  get deviceId(): string | undefined {
    return this.keys?.deviceId;
  }

  start(): void {
    void this.boot();
  }

  stop(): void {
    this.stopped = true;
    if (this.retry !== undefined) (this.options.clearTimer ?? clearTimeout)(this.retry as ReturnType<typeof setTimeout>);
    this.retry = undefined;
    this.markReady();
  }

  private async boot(): Promise<void> {
    try {
      this.keys = await this.options.provider.load(this.options.userId);
    } catch (error) {
      if (this.stopped) return;
      if (error instanceof InsecureBrowserError) {
        console.warn("[device]", error.message);
        this.store.set({ status: "unsupported" });
      } else {
        this.store.set({ status: "failed", message: error instanceof Error ? error.message : String(error) });
      }
      this.markReady();
      return;
    }
    await this.sync();
  }

  /** Read the directory, publish this browser if it isn't listed as it should be. */
  private async sync(): Promise<void> {
    const keys = this.keys;
    if (!keys || this.stopped) return;
    try {
      // Saying which entry is this browser's lets the edge end its sign-in when it is removed.
      const listing = await this.options.edge("GET", `/account/devices?device=${encodeURIComponent(keys.deviceId)}`);
      if (this.stopped) return;
      if (listing.status !== 200) throw new Error(`HTTP ${listing.status}`);
      const body = listing.body as { devices?: unknown; lock?: unknown; lockOffer?: unknown; lockOfferTo?: unknown } | undefined;
      const devices = body?.devices;
      this.lockOffer = body?.lockOffer === "new" || body?.lockOffer === "existing" ? body.lockOffer : undefined;
      this.lockOfferTo = Array.isArray(body?.lockOfferTo) ? body.lockOfferTo.filter((id): id is string => typeof id === "string") : undefined;
      this.applyDirectory(devices, body?.lock ?? null);
      this.lastRead = this.now();
      if (keys.unclaimed && !this.directory.has(keys.deviceId)) {
        // WB-4: keys from before they were tied to a user, and this user's directory has
        // never listed them: someone else's. Drop them and make this user's own.
        await this.options.provider.forget();
        if (this.stopped) return;
        this.keys = await this.options.provider.load(this.options.userId);
        return await this.sync();
      }
      if (keys.unclaimed && this.directory.has(keys.deviceId)) {
        // Listed by this user's directory: theirs. Stamped only now, so a failed read
        // leaves the record to be checked again at the next load (F1-15).
        await this.options.provider.claim?.(this.options.userId);
        if (this.stopped) return;
        const { unclaimed: _, ...claimed } = keys;
        this.keys = claimed;
      }
      const own = this.directory.get(keys.deviceId);
      if (own?.revoked) return this.revokedHere();
      const name = this.options.name ?? thisBrowserName();
      const listed =
        own !== undefined &&
        b64url(own.publicKey) === b64url(keys.noise.publicKey) &&
        Array.isArray(devices) &&
        devices.some((d) => (d as { deviceId?: unknown; name?: unknown; signingKey?: unknown }).deviceId === keys.deviceId && (d as { name?: unknown }).name === name && (d as { signingKey?: unknown }).signingKey === b64url(keys.signingPublic));
      if (!listed) {
        const posted = await this.options.edge("POST", "/account/devices", await publishBody(keys, this.options.userId, name));
        if (this.stopped) return;
        const code = (posted.body as { error?: unknown } | undefined)?.error;
        if (code === "revoked") return this.revokedHere();
        if (posted.status !== 200) throw new Error(`publish: HTTP ${posted.status} ${typeof code === "string" ? code : ""}`.trim());
        const device = (posted.body as { device?: unknown } | undefined)?.device;
        if (device) for (const [id, entry] of parseDirectory([device])) this.directory.set(id, entry);
        this.lockComputed = this.computeLock();
      }
      this.store.set({ status: "ready", deviceId: keys.deviceId });
      this.markReady();
    } catch (error) {
      if (this.stopped) return;
      console.warn("[device] the account device directory:", error instanceof Error ? error.message : String(error));
      this.store.set({ status: "failed", deviceId: keys.deviceId, message: error instanceof Error ? error.message : String(error) });
      this.markReady();
      this.retry = (this.options.setTimer ?? setTimeout)(() => {
        this.retry = undefined;
        void this.sync();
      }, RETRY_MS);
    }
  }

  private revoked = false;

  private revokedHere(): void {
    if (this.revoked) return;
    this.revoked = true;
    this.store.set({ status: "failed", deviceId: this.keys?.deviceId, message: "revoked" });
    this.markReady();
    this.options.onRevoked?.();
  }

  /** A `devices` frame from the registry room (or a read): the whole directory, and the
   * lock record when it came along (`null`: the listing has none; `undefined`: an older
   * edge's frame without it, so the last one stands). */
  applyDirectory(devices: unknown, lock?: unknown): void {
    this.directory = parseDirectory(devices);
    if (lock !== undefined) this.lockRecord = parseLock(lock);
    const own = this.keys && this.directory.get(this.keys.deviceId);
    if (own?.revoked && !this.stopped) this.revokedHere();
    this.lockComputed = this.computeLock();
  }

  /** Work out the chain and the view; the latest call wins. */
  private async computeLock(): Promise<void> {
    const generation = ++this.lockGeneration;
    const offered = this.lockRecord;
    const entries = [...this.directory.values()].map((e) => e.chain);
    const me = this.keys?.deviceId;
    // The pin decides which record counts (F3-4); a new account's pin starts over.
    const applied = this.keys ? await applyPin(this.pin, this.options.userId, offered, entries, me) : { pin: this.pin };
    if (generation !== this.lockGeneration) return;
    const held = applied.refused === "unconfirmed" ? offered : undefined;
    if (JSON.stringify(applied.pin) !== JSON.stringify(this.pin)) {
      this.pin = applied.pin;
      this.pinStorage.save(JSON.stringify(applied.pin));
    }
    const record = this.pin.record;
    let approved: Set<string> | undefined;
    // A record no listed device signed is the edge's word alone: it reads as off.
    const on = !!record?.enabled && (await lockSigned(this.options.userId, record, entries));
    if (on && record) approved = await approvedIds(this.options.userId, record, entries);
    let confirm: LockConfirm | undefined;
    if (held) {
      const by = this.directory.get(held.by);
      if (by && !by.revoked) {
        const ids = await approvedIds(this.options.userId, held, entries);
        const live = [...this.directory.values()].filter((e) => !e.revoked);
        const clash = live.some((e) => e.deviceId !== by.deviceId && e.name.trim().toLowerCase() === by.name.trim().toLowerCase() && by.name.trim() !== "");
        confirm = { sig: held.sig, ...confirmCopy(by, live.filter((e) => ids.has(e.deviceId)).map((e) => e.name), clash) };
      }
    }
    if (generation !== this.lockGeneration) return;
    this.held = held;
    this.approved = on ? (approved ?? new Set()) : undefined;
    const own = me ? this.directory.get(me) : undefined;
    const pending: PendingDevice[] =
      on && me && approved?.has(me)
        ? [...this.directory.values()]
            .filter((e) => !e.revoked && e.deviceId !== me && !approved.has(e.deviceId))
            .map((e) => ({ deviceId: e.deviceId, name: e.name, kind: e.kind, platform: e.platform, joinCode: joinCode(e.chain) }))
        : [];
    const approvers: ApproverDevice[] =
      on && approved
        ? [...this.directory.values()]
            .filter((e) => !e.revoked && e.deviceId !== me && e.kind !== "cloud" && approved.has(e.deviceId))
            .map((e) => ({ deviceId: e.deviceId, name: e.name, kind: e.kind, platform: e.platform }))
        : [];
    const devices: AccountDevice[] = [...this.directory.values()]
      .filter((e) => !e.revoked)
      .map((e) => ({ deviceId: e.deviceId, name: e.name, kind: e.kind, platform: e.platform, self: e.deviceId === me, approved: !on || !!approved?.has(e.deviceId) }));
    this.lockStore.set({
      enabled: on,
      approved: on && !!me && !!approved?.has(me),
      ...(own && !own.revoked ? { joinCode: joinCode(own.chain) } : {}),
      pending,
      // Offered once this browser is listed, and only where it can turn the lock on
      // (F3-5): turning it on approves the listed devices.
      ...(!record && !held && this.lockOffer && own && !own.revoked && (!this.lockOfferTo || (!!me && this.lockOfferTo.includes(me))) ? { offer: this.lockOffer } : {}),
      hasRecoveryCode: on && !!record?.recoveryKey,
      ...(approvers.length > 0 ? { approvers } : {}),
      ...(devices.length > 0 ? { devices } : {}),
      ...(confirm ? { confirm } : {}),
    });
  }

  private signedApproval = async (target: DirectoryEntry, approver: string, sign: (m: string) => Promise<string>, generation: number): Promise<Approval> => ({
    deviceId: approver,
    generation,
    sig: await sign(approvalMessage(this.options.userId, generation, approver, target.chain)),
  });

  private async signWithDevice(message: string): Promise<string> {
    if (!this.keys) throw new Error("this browser has no device key");
    return b64url(await this.keys.sign(new TextEncoder().encode(message)));
  }

  private async post(path: string, body: unknown): Promise<unknown> {
    const res = await this.options.edge("POST", path, body);
    if (res.status !== 200) {
      const message = (res.body as { message?: unknown } | undefined)?.message;
      throw new Error(typeof message === "string" ? message : `HTTP ${res.status}`);
    }
    return res.body;
  }

  /** Approve a device waiting to join (this browser must be approved), with the join code
   * the person compared. The directory is read again first, and the keys signed are the
   * ones that give that code, or nothing is signed (MB-3). */
  async approve(deviceId: string, shownCode: string): Promise<void> {
    await this.sync();
    await this.lockComputed;
    const record = this.lockRecord;
    const target = this.directory.get(deviceId);
    if (!record?.enabled || !this.lockStore.get().approved || !this.keys) throw new Error("this browser isn’t approved");
    if (!target || target.revoked) throw new Error("that device isn’t waiting any more");
    if (joinCode(target.chain) !== shownCode.trim()) throw new Error(KEYS_CHANGED);
    const approval = await this.signedApproval(target, this.keys.deviceId, (m) => this.signWithDevice(m), record.generation);
    await this.post(`/account/devices/${encodeURIComponent(deviceId)}/approve`, { approval });
    await this.sync();
  }

  /** The body of a revocation of `deviceId` by this browser, signed. */
  private async revocation(deviceId: string): Promise<Record<string, unknown>> {
    const by = this.keys?.deviceId;
    if (!by) return {};
    const admission = Math.max(1, this.directory.get(deviceId)?.chain.admission ?? 1);
    const sig = await this.signWithDevice(revocationMessage(this.options.userId, deviceId, admission, by));
    return { by, admission, sig };
  }

  /** Deny a device waiting to join: revoke it, signed. */
  async deny(deviceId: string): Promise<void> {
    await this.post(`/account/devices/${encodeURIComponent(deviceId)}/revoke`, await this.revocation(deviceId));
    await this.sync();
  }

  /** Approve this browser with the recovery code. */
  async recover(text: string): Promise<void> {
    const code = parseRecoveryCode(text);
    if (!code) throw new Error("that isn’t a recovery code");
    const record = this.lockRecord;
    const me = this.keys && this.directory.get(this.keys.deviceId);
    if (!record?.enabled || !me) throw new Error("account lock is off");
    const key = await recoveryKey(code);
    if (record.recoveryKey !== key.publicKey) throw new Error("that recovery code isn’t right");
    const approval = await this.signedApproval(me, RECOVERY_APPROVER, key.sign, record.generation);
    await this.post(`/account/devices/${encodeURIComponent(me.deviceId)}/approve`, { approval });
    await this.sync();
  }

  /** Turn the lock on with this browser as its root; every listed device stays approved.
   * Returns the recovery code, to show once. */
  async enable(): Promise<string> {
    const me = this.keys?.deviceId;
    if (!me || !this.directory.get(me)) throw new Error("this browser isn’t on the account yet");
    const previous = this.lockRecord;
    const generation = (previous?.generation ?? 0) + 1;
    const code = newRecoveryCode();
    const recovery = await recoveryKey(code);
    const unsigned = { enabled: true, generation, seq: (previous?.seq ?? 0) + 1, rootDeviceId: me, recoveryKey: recovery.publicKey, by: me };
    const lock: LockRecord = { ...unsigned, sig: await this.signWithDevice(lockMessage(this.options.userId, unsigned)) };
    const live = [...this.directory.values()].filter((e) => !e.revoked).sort((a, b) => Number(b.deviceId === me) - Number(a.deviceId === me));
    const approvals = [];
    for (const e of live) approvals.push({ deviceId: e.deviceId, approval: await this.signedApproval(e, me, (m) => this.signWithDevice(m), generation) });
    await this.post("/account/lock", { lock, approvals });
    await this.sync();
    return code.match(/.{4}/g)!.join("-");
  }

  /** Not now: the lock prompt doesn't come back on this browser (signed, F3-3). */
  async decline(): Promise<void> {
    const me = this.keys?.deviceId;
    if (!me) throw new Error("this browser has no device key");
    await this.post("/account/lock/decline", { deviceId: me, sig: await this.signWithDevice(declineMessage(this.options.userId, me)) });
    await this.sync();
  }

  /** Accept the lock with signature `sig` that this browser held back (F3-4). */
  async acceptLock(sig: string): Promise<void> {
    const held = this.held;
    if (!held || held.sig !== sig) throw new Error("your account’s lock changed since; check it again");
    this.pin = confirmPin(this.pin, held);
    this.pinStorage.save(JSON.stringify(this.pin));
    this.lockComputed = this.computeLock();
    await this.lockComputed;
  }

  /** Read the directory again (a computer turned this browser down), at most every 10 s. */
  refresh(): Promise<void> {
    if (this.stopped || !this.keys) return Promise.resolve();
    if (this.reading) return this.reading;
    if (this.now() - this.lastRead < REFRESH_FLOOR_MS) return Promise.resolve();
    this.reading = this.sync().finally(() => (this.reading = undefined));
    return this.reading;
  }

  /** The key a computer is listed with, unless revoked or, while the lock is on, not
   * approved by the chain. */
  hostKey(deviceId: string): Uint8Array | undefined {
    const entry = this.directory.get(deviceId);
    if (!entry || entry.revoked) return undefined;
    if (this.approved && !this.approved.has(deviceId)) return undefined;
    return entry.publicKey;
  }

  /** How to reach a computer: Direct Link, or not at all when its Halterio is too old for it
   * (P6). Plaintext is left for a Cloud session's machine, which has no Direct Link; the edge
   * made it and its id, so none of the person's computers can be passed off as one.
   * `speaksDl` is pinned per computer (dl-pins.ts): once true, a later row can't make it
   * false; undefined without a row. */
  async route(deviceId: string, speaksDl: boolean | undefined): Promise<SecureRoute> {
    if (!speaksDl && deviceId.startsWith(CLOUD_DEVICE_PREFIX)) return { kind: "plain" };
    if (speaksDl === false) return { kind: "refuse", reason: `old_computer: ${deviceId} runs a Halterio without Direct Link through the relay` };
    await Promise.race([this.ready, new Promise<void>((resolve) => (this.options.setTimer ?? setTimeout)(() => resolve(), READY_WAIT_MS))]);
    const state = this.store.get();
    if (state.status === "unsupported") return { kind: "refuse", reason: "insecure_browser: this browser can’t keep a key WebCrypto holds" };
    if (!this.keys) return { kind: "refuse", reason: "secure_unavailable: this browser has no device key yet" };
    await this.lockComputed;
    let hostKey = this.hostKey(deviceId);
    if (!hostKey) {
      await this.refresh();
      await this.lockComputed;
      hostKey = this.hostKey(deviceId);
    }
    if (!hostKey) return { kind: "refuse", reason: `secure_unavailable: the account doesn’t list ${deviceId}’s key` };
    return { kind: "noise", key: this.keys.noise, hostKey, ...(this.keys.ephemeral ? { ephemeral: this.keys.ephemeral } : {}) };
  }

  /** Sign-out: take this browser out of the directory (best effort) and delete its keys. */
  async revoke(): Promise<void> {
    this.stop();
    const id = this.keys?.deviceId;
    if (id) {
      try {
        await this.options.edge("POST", `/account/devices/${encodeURIComponent(id)}/revoke`, await this.revocation(id));
      } catch (error) {
        console.warn("[device] couldn’t revoke this browser:", error instanceof Error ? error.message : String(error));
      }
    }
    this.keys = undefined;
    await this.options.provider.forget().catch(() => undefined);
  }
}
