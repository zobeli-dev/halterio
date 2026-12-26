// The browser's account lock pin (F3-4): what a computer keeps (crates/remote
// account_lock.rs `LockPin`), ported for one browser profile.
//
// - The first read of an account takes the directory's record (nothing to compare with)
//   and vouches for the devices it lists while the lock is off.
// - While the pinned lock is off, a record that turns it on is taken only from this
//   browser, a device it vouches for (with the same keys), or once the person accepted it
//   here (`confirmed`). Any other is held back: the browser keeps working as before and
//   shows "Account lock was turned on from …".
// - While it's on, a newer record counts only when a device the pin trusted signed it.
//   A record that is off changes nothing while the pin isn't on (F3-3).

import { approvedIds, lockMessage, verifyB64, type ChainEntry, type LockRecord } from "./account-lock";

export interface Trusted {
  readonly publicKey: string;
  readonly signingKey?: string;
}

export interface LockPin {
  readonly record?: LockRecord;
  /** While the pinned record is on: the devices it approved after the last read. */
  readonly trusted: Readonly<Record<string, Trusted>>;
  /** This browser read the account before: turning the lock on needs a vouched signer. */
  readonly seeded: boolean;
  /** Devices seen while the lock was off, or trusted under a lock since turned off. */
  readonly vouched: Readonly<Record<string, Trusted>>;
  /** The signature of a held-back record the person accepted here. */
  readonly confirmed?: string;
}

export type Refusal = "stale" | "unknown_signer" | "bad_signature" | "untrusted" | "not_in_chain" | "older_generation" | "unconfirmed";

export const EMPTY_PIN: LockPin = { trusted: {}, seeded: false, vouched: {} };

export interface Applied {
  readonly pin: LockPin;
  /** The offered record wasn't taken, and why. */
  readonly refused?: Refusal;
}

const sameKeys = (t: Trusted | undefined, e: ChainEntry): boolean => !!t && t.publicKey === e.publicKey && t.signingKey === e.signingKey;

async function check(pin: LockPin, userId: string, offered: LockRecord, entries: readonly ChainEntry[], local?: string): Promise<Refusal | undefined> {
  const pinned = pin.record;
  if (pinned) {
    if (offered.seq <= pinned.seq) return "stale";
    if (pinned.enabled && offered.generation < pinned.generation) return "older_generation";
  }
  const signer = entries.find((e) => e.deviceId === offered.by && !e.revoked);
  if (!signer?.signingKey) return "unknown_signer";
  if (!(await verifyB64(signer.signingKey, lockMessage(userId, offered), offered.sig))) return "bad_signature";
  const locked = !!pinned?.enabled;
  if (locked && !sameKeys(pin.trusted[offered.by], signer)) return "untrusted";
  if (offered.enabled && !(await approvedIds(userId, offered, entries)).has(offered.by)) return "not_in_chain";
  if (offered.enabled && !locked && pin.seeded) {
    const vouched = local === offered.by || pin.confirmed === offered.sig || sameKeys(pin.vouched[offered.by], signer);
    if (!vouched) return "unconfirmed";
  }
  return undefined;
}

/** Take `offered` if it should replace the pinned record, then work out whom to trust. */
export async function applyPin(pin: LockPin, userId: string, offered: LockRecord | undefined, entries: readonly ChainEntry[], local?: string): Promise<Applied> {
  let next: LockPin = pin;
  let refused: Refusal | undefined;
  const considered = offered && (offered.enabled || pin.record?.enabled) ? offered : undefined;
  if (considered && considered.sig !== pin.record?.sig) {
    refused = await check(pin, userId, considered, entries, local);
    if (!refused) {
      const { confirmed: _, ...rest } = next;
      next = { ...rest, record: considered };
    }
  }
  if (!next.seeded) {
    const vouched: Record<string, Trusted> = { ...next.vouched };
    if (!next.record?.enabled) {
      for (const e of entries) {
        if (e.revoked || !e.signingKey || vouched[e.deviceId]) continue;
        vouched[e.deviceId] = { publicKey: e.publicKey, signingKey: e.signingKey };
      }
    }
    next = { ...next, seeded: true, vouched };
  }
  if (next.record?.enabled) {
    const ids = await approvedIds(userId, next.record, entries);
    const trusted: Record<string, Trusted> = {};
    for (const e of entries) {
      if (e.revoked || !ids.has(e.deviceId)) continue;
      trusted[e.deviceId] = { publicKey: e.publicKey, ...(e.signingKey ? { signingKey: e.signingKey } : {}) };
    }
    next = { ...next, trusted };
  } else if (Object.keys(next.trusted).length > 0) {
    // The lock went off: who it trusted may turn it on again.
    next = { ...next, vouched: { ...next.vouched, ...next.trusted }, trusted: {} };
  }
  return { pin: next, ...(refused ? { refused } : {}) };
}

/** The person accepted `record` (held back as "unconfirmed") here: the next read takes it. */
export const confirmPin = (pin: LockPin, record: LockRecord): LockPin => ({ ...pin, confirmed: record.sig });

/** A pin as JSON stored it; anything unreadable starts over. */
export function parsePin(text: string | null | undefined): LockPin {
  if (!text) return EMPTY_PIN;
  try {
    const v = JSON.parse(text) as Partial<LockPin>;
    if (typeof v !== "object" || v === null) return EMPTY_PIN;
    return {
      ...(v.record ? { record: v.record } : {}),
      trusted: typeof v.trusted === "object" && v.trusted ? v.trusted : {},
      seeded: v.seeded === true,
      vouched: typeof v.vouched === "object" && v.vouched ? v.vouched : {},
      ...(typeof v.confirmed === "string" ? { confirmed: v.confirmed } : {}),
    };
  } catch {
    return EMPTY_PIN;
  }
}
