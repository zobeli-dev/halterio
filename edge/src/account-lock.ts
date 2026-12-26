/**
 * Account lock (docs/design/one-connection-model.md §6, P5) at the edge: the
 * signed messages and the approval chain, ported from
 * `crates/remote/src/account_lock.rs`. The two must stay byte for byte the
 * same; `crates/remote/tests/vectors/account-lock.json` pins them
 * (test/unit/account-lock-vector.test.ts).
 *
 * The edge checks every change the way a host would, so a token alone can't
 * approve a device, turn the lock off or revoke another device while the lock
 * is on. Hosts don't rely on that: they check the chain themselves and pin the
 * lock record (`LockPin`), so a compromised edge can drop or rewind records
 * but can't add a key.
 */

export const RECOVERY_APPROVER = "recovery";

export interface Approval {
  /** The approving device, or "recovery". */
  readonly deviceId: string;
  readonly generation: number;
  /** base64url Ed25519 signature over [`approvalMessage`]. */
  readonly sig: string;
}

export interface LockRecord {
  readonly enabled: boolean;
  readonly generation: number;
  readonly seq: number;
  readonly rootDeviceId: string;
  readonly recoveryKey?: string;
  readonly by: string;
  readonly sig: string;
}

/** What an approval is about: one entry's keys. */
export interface Subject {
  readonly deviceId: string;
  readonly kind: string;
  readonly publicKey: string;
  readonly signingKey?: string;
  /** 1 for a device's first time on the account. */
  readonly admission?: number;
}

/** A directory entry as the chain sees it. */
export interface ChainEntry extends Subject {
  readonly approvedBy?: Approval;
  readonly revokedAt?: number;
}

const admissionOf = (s: { admission?: number }): number => Math.max(1, s.admission ?? 1);

export const approvalMessage = (userId: string, generation: number, approver: string, s: Subject): string =>
  [
    "halterio-account-approve-v1",
    userId,
    String(generation),
    approver,
    s.deviceId,
    s.kind,
    s.publicKey,
    s.signingKey ?? "",
    String(admissionOf(s))
  ].join("\n");

export const lockMessage = (userId: string, r: Omit<LockRecord, "sig">): string =>
  [
    "halterio-account-lock-v1",
    userId,
    String(r.seq),
    String(r.generation),
    r.enabled ? "on" : "off",
    r.rootDeviceId,
    r.recoveryKey ?? "",
    r.by
  ].join("\n");

export const revocationMessage = (userId: string, deviceId: string, admission: number, by: string): string =>
  ["halterio-account-revoke-v1", userId, deviceId, String(Math.max(1, admission)), by].join("\n");

/** What an older device signs to vouch for a newer one turning the lock on
 * (`cosign`, F3-15): the record's fields under a domain of its own, so a
 * co-signature is never also the author's signature over the same bytes. */
export const cosignMessage = (userId: string, r: Omit<LockRecord, "sig">): string =>
  ["halterio-account-lock-cosign-v1", userId, String(r.seq), String(r.generation), r.enabled ? "on" : "off", r.rootDeviceId, r.recoveryKey ?? "", r.by].join(
    "\n"
  );

/** What a device signs to say "not now" to the account lock prompt: it
 * silences the prompt on that device only (F3-3). */
export const declineMessage = (userId: string, deviceId: string): string => ["halterio-account-lock-decline-v1", userId, deviceId].join("\n");

const fromB64url = (text: string): Uint8Array => {
  const b64 = text.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (text.length % 4)) % 4);
  const raw = atob(b64);
  const out = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
  return out;
};

/** Whether `sig` is `key`'s Ed25519 signature over `message` (all base64url). */
export const verifyB64 = async (key: string, message: string, sig: string): Promise<boolean> => {
  try {
    const raw = fromB64url(key);
    const signature = fromB64url(sig);
    if (raw.length !== 32 || signature.length !== 64) return false;
    const imported = await crypto.subtle.importKey("raw", raw, { name: "Ed25519" }, false, ["verify"]);
    return await crypto.subtle.verify({ name: "Ed25519" }, imported, signature, new TextEncoder().encode(message));
  } catch {
    return false;
  }
};

/**
 * The live entries `lock` approves (account_lock.rs `approved_ids`): its root,
 * self-approved for its generation, then every entry an approved device or the
 * recovery key signed for that generation. Revoked entries neither count nor
 * approve. Empty while the lock is off.
 */
export const approvedIds = async (userId: string, lock: LockRecord, entries: readonly ChainEntry[]): Promise<Set<string>> => {
  const approved = new Set<string>();
  if (!lock.enabled) return approved;
  const counts = new Map<string, number>();
  for (const e of entries) if (e.revokedAt === undefined) counts.set(e.deviceId, (counts.get(e.deviceId) ?? 0) + 1);
  const live = entries.filter((e) => e.revokedAt === undefined && counts.get(e.deviceId) === 1);
  const valid = async (e: ChainEntry, key: string | undefined): Promise<boolean> => {
    const a = e.approvedBy;
    if (!a || !key || a.generation !== lock.generation) return false;
    return verifyB64(key, approvalMessage(userId, a.generation, a.deviceId, e), a.sig);
  };
  const root = live.find((e) => e.deviceId === lock.rootDeviceId);
  if (!root || root.approvedBy?.deviceId !== root.deviceId || !(await valid(root, root.signingKey))) return approved;
  approved.add(root.deviceId);
  for (;;) {
    let grew = false;
    for (const e of live) {
      if (approved.has(e.deviceId) || !e.approvedBy) continue;
      const by = e.approvedBy.deviceId;
      const key =
        by === RECOVERY_APPROVER ? lock.recoveryKey : approved.has(by) ? live.find((x) => x.deviceId === by)?.signingKey : undefined;
      if (await valid(e, key)) {
        approved.add(e.deviceId);
        grew = true;
      }
    }
    if (!grew) return approved;
  }
};

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const KEY_RE = /^[A-Za-z0-9_-]{43}$/;
const SIG_RE = /^[A-Za-z0-9_-]{86}$/;
const MAX_COUNTER = 2 ** 40;

const counter = (v: unknown): number | undefined =>
  typeof v === "number" && Number.isInteger(v) && v >= 0 && v < MAX_COUNTER ? v : undefined;

export const parseApproval = (v: unknown): Approval | undefined => {
  if (typeof v !== "object" || v === null) return undefined;
  const a = v as Record<string, unknown>;
  const generation = counter(a.generation);
  if (typeof a.deviceId !== "string" || !ID_RE.test(a.deviceId)) return undefined;
  if (generation === undefined || generation < 1) return undefined;
  if (typeof a.sig !== "string" || !SIG_RE.test(a.sig)) return undefined;
  return { deviceId: a.deviceId, generation, sig: a.sig };
};

export const parseLockRecord = (v: unknown): LockRecord | undefined => {
  if (typeof v !== "object" || v === null) return undefined;
  const r = v as Record<string, unknown>;
  const generation = counter(r.generation);
  const seq = counter(r.seq);
  if (typeof r.enabled !== "boolean" || generation === undefined || seq === undefined || seq < 1) return undefined;
  if (typeof r.rootDeviceId !== "string" || !ID_RE.test(r.rootDeviceId)) return undefined;
  if (typeof r.by !== "string" || !ID_RE.test(r.by)) return undefined;
  if (typeof r.sig !== "string" || !SIG_RE.test(r.sig)) return undefined;
  if (r.recoveryKey !== undefined && (typeof r.recoveryKey !== "string" || !KEY_RE.test(r.recoveryKey))) return undefined;
  if (r.enabled && generation < 1) return undefined;
  return {
    enabled: r.enabled,
    generation,
    seq,
    rootDeviceId: r.rootDeviceId,
    ...(typeof r.recoveryKey === "string" ? { recoveryKey: r.recoveryKey } : {}),
    by: r.by,
    sig: r.sig
  };
};

/** Recovery-code approvals one account may try per [`RECOVERY_WINDOW_MS`]. */
export const RECOVERY_ATTEMPTS = 5;
export const RECOVERY_WINDOW_MS = 60 * 60 * 1000;
