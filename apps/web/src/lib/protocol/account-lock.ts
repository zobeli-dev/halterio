// Account lock (docs/design/one-connection-model.md §6, P5) in the web app: the signed
// messages, the approval chain, join codes and recovery codes, ported from
// crates/remote/src/account_lock.rs. crates/remote/tests/vectors/account-lock.json pins
// the bytes; account-lock.test.ts checks this file against it.
//
// The browser checks the chain against the lock record its pin holds (lock-pin.ts, F3-4),
// so while the lock is on it dials only computers the chain approves, and it shows and
// signs approvals for the devices waiting to join.

import { blake2s } from "@noble/hashes/blake2.js";
import { b64url, fromB64url } from "./device-key";

export const RECOVERY_APPROVER = "recovery";

export interface Approval {
  readonly deviceId: string;
  readonly generation: number;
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

export interface Subject {
  readonly deviceId: string;
  readonly kind: string;
  readonly publicKey: string;
  readonly signingKey?: string;
  readonly admission?: number;
}

export interface ChainEntry extends Subject {
  readonly approvedBy?: Approval;
  readonly revoked: boolean;
}

const encoder = new TextEncoder();
const admissionOf = (s: { admission?: number }): number => Math.max(1, s.admission ?? 1);

export const approvalMessage = (userId: string, generation: number, approver: string, s: Subject): string =>
  ["halterio-account-approve-v1", userId, String(generation), approver, s.deviceId, s.kind, s.publicKey, s.signingKey ?? "", String(admissionOf(s))].join("\n");

export const lockMessage = (userId: string, r: Omit<LockRecord, "sig">): string =>
  ["halterio-account-lock-v1", userId, String(r.seq), String(r.generation), r.enabled ? "on" : "off", r.rootDeviceId, r.recoveryKey ?? "", r.by].join("\n");

export const revocationMessage = (userId: string, deviceId: string, admission: number, by: string): string =>
  ["halterio-account-revoke-v1", userId, deviceId, String(Math.max(1, admission)), by].join("\n");

/** "Not now" to the lock prompt, signed by the device that says it (F3-3). */
export const declineMessage = (userId: string, deviceId: string): string => ["halterio-account-lock-decline-v1", userId, deviceId].join("\n");

/** MB-3: why an Approve was refused: the device's keys aren't the ones its code showed. */
export const KEYS_CHANGED = "That device’s keys changed since its code was shown. Check the code on it again.";

/** account_lock.rs `join_code`: 16 digits of a BLAKE2s over the entry's id, kind and keys. */
export function joinCode(s: Subject): string {
  const parts = [s.deviceId, s.kind, s.publicKey, s.signingKey ?? ""].join("\n");
  const digest = blake2s(new Uint8Array([...encoder.encode("halterio-join-code-v1\0"), ...encoder.encode(parts)]));
  let n = 0n;
  for (const b of digest.subarray(0, 8)) n = (n << 8n) | BigInt(b);
  const digits = (n % 10n ** 16n).toString().padStart(16, "0");
  return digits.match(/.{4}/g)!.join("-");
}

export async function verifyB64(key: string, message: string, sig: string): Promise<boolean> {
  const raw = fromB64url(key);
  const signature = fromB64url(sig);
  if (!raw || !signature || raw.length !== 32 || signature.length !== 64) return false;
  try {
    const imported = await crypto.subtle.importKey("raw", raw as Uint8Array<ArrayBuffer>, { name: "Ed25519" }, false, ["verify"]);
    return await crypto.subtle.verify({ name: "Ed25519" }, imported, signature as Uint8Array<ArrayBuffer>, encoder.encode(message));
  } catch {
    return false;
  }
}

/** account_lock.rs `approved_ids`. Empty while the lock is off. */
export async function approvedIds(userId: string, lock: LockRecord, entries: readonly ChainEntry[]): Promise<Set<string>> {
  const approved = new Set<string>();
  if (!lock.enabled) return approved;
  const counts = new Map<string, number>();
  for (const e of entries) if (!e.revoked) counts.set(e.deviceId, (counts.get(e.deviceId) ?? 0) + 1);
  const live = entries.filter((e) => !e.revoked && counts.get(e.deviceId) === 1);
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
      const key = by === RECOVERY_APPROVER ? lock.recoveryKey : approved.has(by) ? live.find((x) => x.deviceId === by)?.signingKey : undefined;
      if (await valid(e, key)) {
        approved.add(e.deviceId);
        grew = true;
      }
    }
    if (!grew) return approved;
  }
}

/** Whether `lock` checks out as signed by a live entry (a browser's first look, no pin). */
export async function lockSigned(userId: string, lock: LockRecord, entries: readonly ChainEntry[]): Promise<boolean> {
  const signer = entries.find((e) => e.deviceId === lock.by && !e.revoked);
  return !!signer?.signingKey && verifyB64(signer.signingKey, lockMessage(userId, lock), lock.sig);
}

// ───────────────────────────── recovery codes ─────────────────────────────

const CROCKFORD = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/** account_lock.rs `RecoveryCode::parse`: 24 Crockford characters, case, spaces and dashes ignored. */
export function parseRecoveryCode(text: string): string | undefined {
  let out = "";
  for (const raw of text.toUpperCase()) {
    // Whitespace (a Windows \r\n, a non-breaking space) and dashes (‐ – — −) don't matter.
    if (/\s/u.test(raw) || /[-\u2010-\u2015\u2212]/u.test(raw)) continue;
    const c = raw === "O" ? "0" : raw === "I" || raw === "L" ? "1" : raw;
    if (!CROCKFORD.includes(c)) return undefined;
    out += c;
  }
  return out.length === 24 ? out : undefined;
}

/** `XXXX-XXXX-…`. */
export const displayRecoveryCode = (code: string): string => code.match(/.{1,4}/g)!.join("-");

// An Ed25519 seed wrapped as PKCS#8, the only way WebCrypto imports a raw seed.
const PKCS8_ED25519 = Uint8Array.from([0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20]);

/** The recovery code's signing key (seed = BLAKE2s over a domain and the code). */
export async function recoveryKey(code: string): Promise<{ publicKey: string; sign: (message: string) => Promise<string> }> {
  const seed = blake2s(new Uint8Array([...encoder.encode("halterio-recovery-key-v1\0"), ...encoder.encode(code)]));
  const pkcs8 = new Uint8Array([...PKCS8_ED25519, ...seed]);
  const privateKey = await crypto.subtle.importKey("pkcs8", pkcs8, { name: "Ed25519" }, true, ["sign"]);
  // The public key from the private key's JWK (`x`): WebCrypto has no derive call.
  const jwk = (await crypto.subtle.exportKey("jwk", privateKey)) as JsonWebKey;
  const publicKey = jwk.x ?? "";
  return {
    publicKey,
    sign: async (message) => b64url(new Uint8Array(await crypto.subtle.sign({ name: "Ed25519" }, privateKey, encoder.encode(message)))),
  };
}
