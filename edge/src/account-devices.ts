/**
 * The account device directory (docs/design/one-connection-model.md §3, P1):
 * per user, the public keys of the devices signed in to the account. Hosts
 * mirror it into their Direct Link paired-device store, so a signed-in phone
 * or computer can resume Direct Link with a host without a QR code.
 *
 * Stored in a RegistryRoom instance named `acct1/{userId}` (the user id comes
 * from the verified token only, never from the request), in its own table.
 * A change is pushed to every `reg1/{orgId}/{userId}` room this user's
 * devices called from, which forwards it as a `devices` frame to the sockets
 * that asked for it in their hello (`watch: ["devices"]`). Nothing polls.
 *
 * Rules (P1, with P5's account lock in account-lock.ts):
 * - An entry proves its keys: `proof` is an Ed25519 signature by
 *   `signingKey` over [`proofMessage`], which binds the user, the device id,
 *   its kind and both keys. A proof made for one account is useless on
 *   another.
 * - Keys are pinned. A device id keeps the keys it was first published with,
 *   and a key belongs to one device id, revoked ones included. A token holder
 *   can add a device of its own (hosts show it with its kind's default
 *   scopes) or revoke one, but can't swap the key behind an existing device.
 * - A revoked id stays revoked: publishing it again is refused, lock on or
 *   off, unless the device revoked itself with a signature (sign-out, P5).
 *   Then it comes back with the same keys and a higher `admission`, which
 *   approvals bind, so it needs a new approval while the lock is on. A
 *   device another one removed never comes back: removing is how the person
 *   answers a stolen phone or laptop, whose keys and refresh token the thief
 *   holds.
 * - Seniority: `firstAddedAt` is when the id first joined. Signing in again
 *   after a sign-out keeps it (F3-8), so who may turn the lock on doesn't
 *   change with signing out and in.
 * - Revoked rows a device removed recently aren't pruned
 *   ([`RECENT_REMOVAL_MS`]), and publishes and revokes are rate-limited per
 *   account ([`DeviceDirectory.allowChange`]), so a token holder can't flush
 *   the removal facts the lock's turn-on rule reads (F3-1).
 * - At most [`MAX_DEVICES`] live entries per user.
 * - Cloud computers are published by the CloudAccount DO from the key the
 *   machine reported once (D-06); a bearer can't publish `kind: "cloud"`.
 * - A browser (the web app, P3) publishes `kind: "browser"` with a
 *   non-extractable WebCrypto key; hosts give it a browser's scopes.
 */

import type { Approval, LockRecord } from "./account-lock";

export type DeviceKind = "computer" | "phone" | "browser" | "cloud";

/** The device-room nudge that tells a Cloud computer the directory changed
 * (crates/engine/src/cloud_computer_link.rs `DIRECTORY_NUDGE`). */
export const DIRECTORY_NUDGE = "account-devices";

export interface AccountDevice {
  readonly deviceId: string;
  readonly kind: DeviceKind;
  readonly name: string;
  readonly platform: string;
  /** X25519 Noise static key, base64url (32 bytes). */
  readonly publicKey: string;
  /** Ed25519 key, base64url (32 bytes). Absent for a Cloud computer, which
   * the edge publishes itself. */
  readonly signingKey?: string;
  /** Where the device takes Direct Link connections, when it does
   * (`host:port` or a `ws(s)://` URL). Hints, like mDNS: the handshake checks
   * the key. */
  readonly addresses?: readonly string[];
  /** Epoch ms. */
  readonly addedAt: number;
  readonly updatedAt: number;
  readonly revokedAt?: number;
  /** The device that asked for the revoke, when it said. */
  readonly revokedBy?: string;
  /** The device revoked itself with a signature (sign-out): it may sign in
   * again with the same keys (P5). */
  readonly selfRevoked?: boolean;
  /** How many times this id has joined the account (1 when absent). */
  readonly admission?: number;
  /** When the id first joined (epoch ms); `addedAt` when absent. Kept when
   * it signs in again after a sign-out (F3-8). */
  readonly firstAddedAt?: number;
  /** It was removed, signed, by this device while that one was the oldest
   * of the rest: it doesn't hold that device back from turning the lock on
   * (F3-5, the next-oldest inherits). */
  readonly inheritedBy?: string;
  /** The approval that lets it in while the account lock is on (P5). */
  readonly approvedBy?: Approval;
}

/** Whether the account lock prompt is due: `new` for an account whose
 * directory started on a P5 edge (turn it on and show the recovery code),
 * `existing` for one from before (ask once). */
export type LockOffer = "new" | "existing";

export interface PublishInput {
  readonly deviceId: string;
  readonly kind: DeviceKind;
  readonly name: string;
  readonly platform: string;
  readonly publicKey: string;
  readonly signingKey?: string;
  readonly addresses: readonly string[];
  readonly proof?: string;
}

/** Live entries kept per user. */
export const MAX_DEVICES = 200;
/** Revoked entries kept per user (oldest dropped first). Their keys stay
 * refused as long as they're kept. */
export const MAX_REVOKED = 400;
/** How long a device another one removed still counts among the account's
 * older devices when the lock is turned on, and is kept from pruning (F3-1,
 * F3-5). A removed device never comes back, so this is a delay, not a
 * barrier: a token holder who removes the person's oldest device holds the
 * lock back this long, and the refusal names that device. Three days keeps
 * that delay short while giving the person time to see the removal banner. */
export const RECENT_REMOVAL_MS = 3 * 24 * 3600 * 1000;
/** Per-account limits on directory changes (F3-1): new devices (and devices
 * signing in again after a sign-out), revokes, and "not now" answers, per hour and per day. Far
 * above what a person setting up devices does. */
export const CHANGE_LIMITS = {
  publish: { hour: 60, day: 200 },
  revoke: { hour: 120, day: 400 },
  decline: { hour: 20, day: 50 }
} as const;
export type ChangeKind = keyof typeof CHANGE_LIMITS;

/** When `d` first joined the account: what the lock's turn-on rule compares. */
export const seniority = (d: AccountDevice): number => d.firstAddedAt ?? d.addedAt;

/** Orgs a change fans out to. */
export const MAX_ORGS = 32;
const MAX_ADDRESSES = 8;
const MAX_ADDRESS_LEN = 256;
const MAX_NAME = 64;
const MAX_PLATFORM = 32;
const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const KEY_RE = /^[A-Za-z0-9_-]{43}$/;
const SIG_RE = /^[A-Za-z0-9_-]{86}$/;
const ADDRESS_RE = /^[\x21-\x7e]+$/;

/** The message a device's `proof` signs. Fixed domain, one field per line,
 * so no field can run into the next. Mirrors `crates/remote/src/identity.rs`
 * `directory_proof_message`. */
export const proofMessage = (userId: string, d: { deviceId: string; kind: string; publicKey: string; signingKey: string }): string =>
  ["halterio-account-device-v1", userId, d.deviceId, d.kind, d.publicKey, d.signingKey].join("\n");

const fromB64url = (text: string): Uint8Array => {
  const b64 = text.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (text.length % 4)) % 4);
  const raw = atob(b64);
  const out = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
  return out;
};

/** Whether `proof` is `signingKey`'s Ed25519 signature over the entry's
 * [`proofMessage`] for `userId`. */
export const verifyProof = async (userId: string, input: PublishInput): Promise<boolean> => {
  if (!input.signingKey || !input.proof) return false;
  try {
    const key = await crypto.subtle.importKey("raw", fromB64url(input.signingKey), { name: "Ed25519" }, false, ["verify"]);
    const message = new TextEncoder().encode(
      proofMessage(userId, { deviceId: input.deviceId, kind: input.kind, publicKey: input.publicKey, signingKey: input.signingKey })
    );
    return await crypto.subtle.verify({ name: "Ed25519" }, key, fromB64url(input.proof), message);
  } catch {
    return false;
  }
};

/** Printable text without control characters, trimmed and cut to `max`. */
const cleanText = (value: unknown, max: number): string | undefined => {
  if (typeof value !== "string") return undefined;
  // eslint-disable-next-line no-control-regex
  const text = value.replace(/[\u0000-\u001f\u007f-\u009f]/g, "").trim();
  if (text.length === 0) return undefined;
  return [...text].slice(0, max).join("");
};

export type Parsed<T> = { ok: true; value: T } | { ok: false; message: string };

/** Validate a publish body. `kind: "cloud"` is refused here: only the
 * CloudAccount DO publishes those ([`parseSystemPublish`]). */
export const parsePublish = (body: unknown): Parsed<PublishInput> => {
  const parsed = parseEntry(body);
  if (!parsed.ok) return parsed;
  if (parsed.value.kind === "cloud") return { ok: false, message: "Cloud computers are added by Halterio" };
  if (!parsed.value.signingKey) return { ok: false, message: "signingKey required" };
  const proof = (body as Record<string, unknown>).proof;
  if (typeof proof !== "string" || !SIG_RE.test(proof)) return { ok: false, message: "proof required" };
  return { ok: true, value: { ...parsed.value, proof } };
};

/** The CloudAccount DO's publish of a Cloud computer (no signing key yet). */
export const parseSystemPublish = (body: unknown): Parsed<PublishInput> => {
  const parsed = parseEntry(body);
  if (!parsed.ok) return parsed;
  if (parsed.value.kind !== "cloud") return { ok: false, message: "only Cloud computers" };
  return parsed;
};

const parseEntry = (body: unknown): Parsed<PublishInput> => {
  if (typeof body !== "object" || body === null) return { ok: false, message: "malformed body" };
  const b = body as Record<string, unknown>;
  if (typeof b.deviceId !== "string" || !ID_RE.test(b.deviceId)) return { ok: false, message: "bad deviceId" };
  if (b.kind !== "computer" && b.kind !== "phone" && b.kind !== "browser" && b.kind !== "cloud") return { ok: false, message: "bad kind" };
  if (typeof b.publicKey !== "string" || !KEY_RE.test(b.publicKey)) return { ok: false, message: "bad publicKey" };
  if (b.signingKey !== undefined && (typeof b.signingKey !== "string" || !KEY_RE.test(b.signingKey))) {
    return { ok: false, message: "bad signingKey" };
  }
  const name = cleanText(b.name, MAX_NAME) ?? "Device";
  const platform = cleanText(b.platform, MAX_PLATFORM) ?? "";
  let addresses: string[] = [];
  if (b.addresses !== undefined) {
    if (!Array.isArray(b.addresses) || b.addresses.length > MAX_ADDRESSES) return { ok: false, message: "bad addresses" };
    for (const a of b.addresses) {
      if (typeof a !== "string" || a.length > MAX_ADDRESS_LEN || !ADDRESS_RE.test(a)) return { ok: false, message: "bad addresses" };
    }
    addresses = [...new Set(b.addresses as string[])];
  }
  return {
    ok: true,
    value: {
      deviceId: b.deviceId,
      kind: b.kind,
      name,
      platform,
      publicKey: b.publicKey,
      ...(typeof b.signingKey === "string" ? { signingKey: b.signingKey } : {}),
      addresses
    }
  };
};

export type PublishOutcome =
  | { ok: true; device: AccountDevice; changed: boolean }
  | { ok: false; status: number; code: string; message: string };

/** The subset of `SqlStorage` the directory uses (FakeSql in unit tests). */
export interface DirectorySql {
  exec<T extends Record<string, SqlStorageValue>>(query: string, ...bindings: unknown[]): Iterable<T>;
}

/** One user's directory over its room's SQLite. */
export class DeviceDirectory {
  constructor(private readonly sql: DirectorySql) {
    sql.exec(
      "CREATE TABLE IF NOT EXISTS account_devices (device_id TEXT PRIMARY KEY, public_key TEXT NOT NULL, signing_key TEXT, entry TEXT NOT NULL, revoked INTEGER NOT NULL, updated_at INTEGER NOT NULL)"
    );
    sql.exec("CREATE TABLE IF NOT EXISTS account_orgs (org_id TEXT PRIMARY KEY, seen_at INTEGER NOT NULL)");
    sql.exec("CREATE TABLE IF NOT EXISTS account_lock (k TEXT PRIMARY KEY, v TEXT NOT NULL)");
    sql.exec("CREATE TABLE IF NOT EXISTS account_recovery_attempts (at INTEGER NOT NULL)");
    sql.exec("CREATE TABLE IF NOT EXISTS account_changes (kind TEXT NOT NULL, at INTEGER NOT NULL)");
  }

  /** Count a directory change of `kind`; false when the account is over its
   * hourly or daily limit ([`CHANGE_LIMITS`]). */
  allowChange(kind: ChangeKind, now: number): boolean {
    const day = 24 * 3600 * 1000;
    this.sql.exec("DELETE FROM account_changes WHERE at < ?", now - day);
    const count = (since: number) =>
      Number([...this.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM account_changes WHERE kind = ? AND at >= ?", kind, since)][0]?.n ?? 0);
    const limit = CHANGE_LIMITS[kind];
    if (count(now - 3600 * 1000) >= limit.hour || count(now - day) >= limit.day) return false;
    this.sql.exec("INSERT INTO account_changes (kind, at) VALUES (?, ?)", kind, now);
    return true;
  }

  /** Whether `input` would add a device or bring one back (not a refresh of
   * a live entry): what [`allowChange`] counts. */
  isAdmission(input: PublishInput): boolean {
    const existing = this.get(input.deviceId);
    return !existing || existing.revokedAt !== undefined;
  }

  list(): AccountDevice[] {
    const out: AccountDevice[] = [];
    for (const row of this.sql.exec<{ entry: string }>("SELECT entry FROM account_devices ORDER BY updated_at, device_id")) {
      out.push(JSON.parse(row.entry) as AccountDevice);
    }
    return out;
  }

  get(deviceId: string): AccountDevice | undefined {
    const row = [...this.sql.exec<{ entry: string }>("SELECT entry FROM account_devices WHERE device_id = ?", deviceId)][0];
    return row ? (JSON.parse(row.entry) as AccountDevice) : undefined;
  }

  /** Add or refresh an entry whose proof (if any) was already checked. */
  publish(input: PublishInput, now: number): PublishOutcome {
    const existing = this.get(input.deviceId);
    if (existing) {
      if (existing.revokedAt !== undefined) {
        const sameKeys =
          existing.kind === input.kind && existing.publicKey === input.publicKey && (existing.signingKey ?? "") === (input.signingKey ?? "");
        // Signed out: it may sign in again. Removed by another device: never
        // (a stolen device's keys stay out).
        if (!existing.selfRevoked || !sameKeys) {
          return { ok: false, status: 409, code: "revoked", message: "This device was removed from the account." };
        }
        // A new admission, keeping when the id first joined (F3-8).
        const { revokedAt: _r, revokedBy: _b, selfRevoked: _s, approvedBy: _a, inheritedBy: _i, ...rest } = existing;
        const device: AccountDevice = {
          ...rest,
          name: input.name,
          platform: input.platform,
          addresses: input.addresses,
          admission: (existing.admission ?? 1) + 1,
          firstAddedAt: seniority(existing),
          addedAt: now,
          updatedAt: now
        };
        this.save(device);
        return { ok: true, device, changed: true };
      }
      if (existing.kind !== input.kind || existing.publicKey !== input.publicKey || (existing.signingKey ?? "") !== (input.signingKey ?? "")) {
        return { ok: false, status: 409, code: "key_changed", message: "This device id is already listed with other keys." };
      }
      const same =
        existing.name === input.name &&
        existing.platform === input.platform &&
        JSON.stringify(existing.addresses ?? []) === JSON.stringify(input.addresses);
      if (same) return { ok: true, device: existing, changed: false };
      const device: AccountDevice = { ...existing, name: input.name, platform: input.platform, addresses: input.addresses, updatedAt: now };
      this.save(device);
      return { ok: true, device, changed: true };
    }
    const clash = [
      ...this.sql.exec<{ device_id: string }>(
        "SELECT device_id FROM account_devices WHERE public_key IN (?, ?) OR signing_key IN (?, ?) LIMIT 1",
        input.publicKey,
        input.signingKey ?? input.publicKey,
        input.publicKey,
        input.signingKey ?? input.publicKey
      )
    ][0];
    if (clash) return { ok: false, status: 409, code: "key_in_use", message: "This key already belongs to another device." };
    const live = Number([...this.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM account_devices WHERE revoked = 0")][0]?.n ?? 0);
    const any = Number([...this.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM account_devices")][0]?.n ?? 0);
    // A directory that starts on this edge belongs to a new account: its
    // first device turns the lock on (§11).
    if (any === 0 && this.getMeta("lock") === undefined) this.setMeta("fresh", "1");
    if (live >= MAX_DEVICES) {
      return { ok: false, status: 429, code: "too_many_devices", message: `An account keeps at most ${MAX_DEVICES} devices. Remove some first.` };
    }
    const device: AccountDevice = {
      deviceId: input.deviceId,
      kind: input.kind,
      name: input.name,
      platform: input.platform,
      publicKey: input.publicKey,
      ...(input.signingKey ? { signingKey: input.signingKey } : {}),
      addresses: input.addresses,
      addedAt: now,
      updatedAt: now
    };
    this.save(device);
    return { ok: true, device, changed: true };
  }

  /** Mark `deviceId` revoked. Undefined for an unknown id; an already
   * revoked one comes back unchanged. */
  revoke(
    deviceId: string,
    by: string | undefined,
    now: number,
    selfSigned = false,
    inheritedBy?: string
  ): { device: AccountDevice; changed: boolean } | undefined {
    const existing = this.get(deviceId);
    if (!existing) return undefined;
    if (existing.revokedAt !== undefined) return { device: existing, changed: false };
    const device: AccountDevice = {
      ...existing,
      addresses: [],
      revokedAt: now,
      ...(by ? { revokedBy: by } : {}),
      ...(selfSigned ? { selfRevoked: true } : {}),
      ...(inheritedBy ? { inheritedBy } : {}),
      updatedAt: now
    };
    this.save(device);
    this.pruneRevoked(now);
    return { device, changed: true };
  }

  /** Record `approval` on a live entry. */
  approve(deviceId: string, approval: Approval, now: number): AccountDevice | undefined {
    const existing = this.get(deviceId);
    if (!existing || existing.revokedAt !== undefined) return undefined;
    const device: AccountDevice = { ...existing, approvedBy: approval, updatedAt: now };
    this.save(device);
    return device;
  }

  /** The account lock record, when one was ever set. */
  lock(): LockRecord | undefined {
    const text = this.getMeta("lock");
    return text === undefined ? undefined : (JSON.parse(text) as LockRecord);
  }

  saveLock(record: LockRecord): void {
    this.setMeta("lock", JSON.stringify(record));
  }

  /** Whether to offer the lock, and how ([`LockOffer`]). An account-wide
   * "not now" from before F3-3 still counts. */
  lockOffer(): LockOffer | undefined {
    if (this.getMeta("lock") !== undefined || this.getMeta("declined") !== undefined) return undefined;
    const live = Number([...this.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM account_devices WHERE revoked = 0")][0]?.n ?? 0);
    if (live === 0) return undefined;
    return this.getMeta("fresh") === "1" ? "new" : "existing";
  }

  /** Device `deviceId` said not now to the lock prompt: don't ask it again
   * (F3-3: the prompt stays on the account's other devices). */
  declineLock(deviceId: string, now: number): void {
    if (this.getMeta("lock") === undefined) this.setMeta(`declined:${deviceId}`, String(now));
  }

  /** The devices that said not now to the lock prompt. */
  declinedBy(): Set<string> {
    const out = new Set<string>();
    for (const row of this.sql.exec<{ k: string }>("SELECT k FROM account_lock WHERE k LIKE 'declined:%'")) {
      out.add(row.k.slice("declined:".length));
    }
    return out;
  }

  /** Count a recovery-code attempt; false when the account is out of them. */
  recoveryAttempt(now: number, limit: number, windowMs: number): boolean {
    this.sql.exec("DELETE FROM account_recovery_attempts WHERE at < ?", now - windowMs);
    const n = Number([...this.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM account_recovery_attempts")][0]?.n ?? 0);
    if (n >= limit) return false;
    this.sql.exec("INSERT INTO account_recovery_attempts (at) VALUES (?)", now);
    return true;
  }

  private getMeta(key: string): string | undefined {
    return [...this.sql.exec<{ v: string }>("SELECT v FROM account_lock WHERE k = ?", key)][0]?.v;
  }

  private setMeta(key: string, value: string): void {
    this.sql.exec("INSERT INTO account_lock (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v", key, value);
  }

  /** Remember an org this user's devices call from (the fan-out list). */
  noteOrg(orgId: string, now: number): void {
    if (!ID_RE.test(orgId)) return;
    this.sql.exec(
      "INSERT INTO account_orgs (org_id, seen_at) VALUES (?, ?) ON CONFLICT(org_id) DO UPDATE SET seen_at = excluded.seen_at",
      orgId,
      now
    );
    this.sql.exec(
      "DELETE FROM account_orgs WHERE org_id NOT IN (SELECT org_id FROM account_orgs ORDER BY seen_at DESC LIMIT ?)",
      MAX_ORGS
    );
  }

  orgs(): string[] {
    return [...this.sql.exec<{ org_id: string }>("SELECT org_id FROM account_orgs ORDER BY seen_at DESC")].map((r) => r.org_id);
  }

  private save(device: AccountDevice): void {
    this.sql.exec(
      "INSERT INTO account_devices (device_id, public_key, signing_key, entry, revoked, updated_at) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(device_id) DO UPDATE SET public_key = excluded.public_key, signing_key = excluded.signing_key, entry = excluded.entry, revoked = excluded.revoked, updated_at = excluded.updated_at",
      device.deviceId,
      device.publicKey,
      device.signingKey ?? null,
      JSON.stringify(device),
      device.revokedAt === undefined ? 0 : 1,
      device.updatedAt
    );
  }

  /** Drop the oldest revoked rows past [`MAX_REVOKED`], but never one
   * removed in the last [`RECENT_REMOVAL_MS`]: the lock's turn-on rule reads
   * those (F3-1). The rate limits keep that set bounded. */
  private pruneRevoked(now: number): void {
    this.sql.exec(
      "DELETE FROM account_devices WHERE revoked = 1 AND updated_at < ? AND device_id NOT IN (SELECT device_id FROM account_devices WHERE revoked = 1 ORDER BY updated_at DESC LIMIT ?)",
      now - RECENT_REMOVAL_MS,
      MAX_REVOKED
    );
  }
}
