/**
 * The account lock's directory changes (docs/design/one-connection-model.md
 * §6, P5), checked here the way hosts check them (account-lock.ts):
 *
 *   POST /account/devices/{id}/approve  {approval: {deviceId, generation, sig}}
 *   POST /account/devices/{id}/revoke   {by, admission?, sig?}
 *   POST /account/lock                  {lock, approvals?: [{deviceId, approval}]}
 *   POST /account/lock/decline          {deviceId, sig}
 *
 * - **Approve.** The lock is on, the approval is for its generation, and the
 *   approver is approved by it (or is the recovery key, at most
 *   [`RECOVERY_ATTEMPTS`] tries an hour per account).
 * - **Revoke.** While the lock is on, a revocation is signed by the device
 *   itself or by an approved device; a bearer alone can't remove one. With the
 *   lock off an unsigned revoke still works (P1 clients), and a signed one by
 *   the device itself (sign-out) lets it sign in again later.
 * - **Lock.** A new record has the next `seq` (1 for the first) and a
 *   generation at most one above the current one (F3-3), is signed by `by`,
 *   and `by` is approved by the current record when that one is on (and by
 *   the new one when that one is on). A record that is off only replaces one
 *   that is on. Its approvals are applied with it, all or none: the root's
 *   own for a new generation, and, when the lock is first turned on, every
 *   device the person had.
 * - **Turning it on** (from no record, or one that is off) is up to the
 *   account's oldest devices (EC-2): `by` must not have joined
 *   ([`seniority`]) after another device that can sign, unless one of those
 *   co-signs the record (`cosign: {deviceId, sig}` over [`cosignMessage`]).
 *   A device another one removed in the last [`RECENT_REMOVAL_MS`] still
 *   counts, so a token holder can't clear the way by removing the person's
 *   devices first; it can only delay the lock that long (a removed device
 *   never comes back, account-devices.ts). One removed, signed, by the
 *   device that was then the oldest of the rest doesn't hold that device back: the
 *   next-oldest inherits (F3-5). The refusal names every device in the way.
 * - **Not now** is per device and signed by it ([`declineMessage`]), so a
 *   token holder can't silence the prompt on the person's devices (F3-3).
 */
import {
  RECOVERY_APPROVER,
  RECOVERY_ATTEMPTS,
  RECOVERY_WINDOW_MS,
  approvalMessage,
  approvedIds,
  cosignMessage,
  declineMessage,
  lockMessage,
  parseApproval,
  parseLockRecord,
  revocationMessage,
  verifyB64,
  type Approval,
  type ChainEntry,
  type LockRecord
} from "./account-lock";
import { RECENT_REMOVAL_MS, seniority, type AccountDevice, type DeviceDirectory } from "./account-devices";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const SIG_RE = /^[A-Za-z0-9_-]{86}$/;
/** Approvals one lock change may carry (the directory's live cap). */
const MAX_APPROVALS = 200;
export { RECENT_REMOVAL_MS };

export interface LockOutcome {
  readonly status: number;
  readonly body: unknown;
  /** The directory changed: fan it out. */
  readonly changed: boolean;
}

const fail = (status: number, error: string, message: string): LockOutcome => ({ status, body: { error, message }, changed: false });

/** The directory as the chain reads it. */
const chain = (devices: readonly AccountDevice[]): readonly ChainEntry[] => devices;

export const approveDevice = async (
  directory: DeviceDirectory,
  userId: string,
  deviceId: string,
  body: unknown,
  now: number
): Promise<LockOutcome> => {
  const approval = parseApproval((body as { approval?: unknown } | null)?.approval);
  if (!approval) return fail(400, "bad_request", "approval required");
  const lock = directory.lock();
  if (!lock?.enabled) return fail(409, "lock_off", "Account lock is off: devices don’t need approval.");
  const target = directory.get(deviceId);
  if (!target || target.revokedAt !== undefined) return fail(404, "unknown_device", "No such device on this account.");
  if (approval.generation !== lock.generation) return fail(409, "stale_lock", "The account lock changed. Try again.");
  const devices = directory.list();
  const approved = await approvedIds(userId, lock, chain(devices));
  if (approved.has(deviceId)) return { status: 200, body: { device: target, changed: false }, changed: false };
  let key: string | undefined;
  if (approval.deviceId === RECOVERY_APPROVER) {
    if (!directory.recoveryAttempt(now, RECOVERY_ATTEMPTS, RECOVERY_WINDOW_MS)) {
      return fail(429, "too_many_attempts", "Too many recovery attempts. Try again in an hour.");
    }
    key = lock.recoveryKey;
    if (!key) return fail(409, "no_recovery_code", "This account has no recovery code.");
  } else {
    if (!approved.has(approval.deviceId)) return fail(403, "not_approved", "Only an approved device can approve another.");
    key = devices.find((d) => d.deviceId === approval.deviceId && d.revokedAt === undefined)?.signingKey;
  }
  if (!key || !(await verifyB64(key, approvalMessage(userId, approval.generation, approval.deviceId, target), approval.sig))) {
    return approval.deviceId === RECOVERY_APPROVER
      ? fail(403, "bad_recovery_code", "That recovery code isn’t right.")
      : fail(400, "bad_signature", "The approval’s signature doesn’t check out.");
  }
  const device = directory.approve(deviceId, approval, now);
  return { status: 200, body: { device, changed: true }, changed: true };
};

export const revokeDevice = async (
  directory: DeviceDirectory,
  userId: string,
  deviceId: string,
  body: unknown,
  now: number
): Promise<LockOutcome> => {
  const b = (typeof body === "object" && body !== null ? body : {}) as Record<string, unknown>;
  const by = typeof b.by === "string" && ID_RE.test(b.by) ? b.by : undefined;
  const sig = typeof b.sig === "string" && SIG_RE.test(b.sig) ? b.sig : undefined;
  const target = directory.get(deviceId);
  if (!target) return fail(404, "unknown_device", "No such device on this account.");
  if (target.revokedAt !== undefined) return { status: 200, body: { device: target, changed: false }, changed: false };
  const admission = target.admission ?? 1;
  const lock = directory.lock();
  let signed = false;
  if (by && sig) {
    const signer = by === deviceId ? target : directory.get(by);
    const key = signer && signer.revokedAt === undefined ? signer.signingKey : undefined;
    signed = !!key && (await verifyB64(key, revocationMessage(userId, deviceId, admission, by), sig));
    if (!signed) return fail(400, "bad_signature", "The revocation’s signature doesn’t check out.");
  }
  if (lock?.enabled) {
    if (!signed || !by) return fail(403, "signed_revocation_required", "With account lock on, a device is removed from an approved device.");
    if (by !== deviceId && !(await approvedIds(userId, lock, chain(directory.list()))).has(by)) {
      return fail(403, "not_approved", "Only an approved device can remove another.");
    }
  }
  // F3-5: a signed removal of the oldest device by the next-oldest passes
  // the turn-on rule to it.
  let heir: string | undefined;
  if (signed && by && by !== deviceId && !lock?.enabled) {
    const devices = directory.list();
    const signer = devices.find((d) => d.deviceId === by && d.revokedAt === undefined);
    const older = signer ? olderDevices(devices, signer, now) : [];
    if (older.length === 1 && older[0]!.deviceId === deviceId) heir = by;
  }
  const outcome = directory.revoke(deviceId, by, now, signed && by === deviceId, heir);
  return { status: 200, body: { device: outcome?.device, changed: outcome?.changed ?? false }, changed: outcome?.changed ?? false };
};

interface Batch {
  readonly lock: LockRecord;
  readonly approvals: readonly { deviceId: string; approval: Approval }[];
  /** An older device's signature over the same record (turning it on). */
  readonly cosign?: { deviceId: string; sig: string };
}

const parseBatch = (body: unknown): Batch | undefined => {
  if (typeof body !== "object" || body === null) return undefined;
  const b = body as Record<string, unknown>;
  const lock = parseLockRecord(b.lock);
  if (!lock) return undefined;
  const raw = b.approvals ?? [];
  if (!Array.isArray(raw) || raw.length > MAX_APPROVALS) return undefined;
  const approvals: { deviceId: string; approval: Approval }[] = [];
  for (const item of raw) {
    const i = item as Record<string, unknown> | null;
    const approval = parseApproval(i?.approval);
    if (!i || typeof i.deviceId !== "string" || !ID_RE.test(i.deviceId) || !approval) return undefined;
    approvals.push({ deviceId: i.deviceId, approval });
  }
  let cosign: Batch["cosign"];
  if (b.cosign !== undefined) {
    const c = b.cosign as Record<string, unknown> | null;
    if (!c || typeof c.deviceId !== "string" || !ID_RE.test(c.deviceId) || typeof c.sig !== "string" || !SIG_RE.test(c.sig)) return undefined;
    cosign = { deviceId: c.deviceId, sig: c.sig };
  }
  return { lock, approvals, ...(cosign ? { cosign } : {}) };
};

/** The devices that joined the account before `signer` and could sign:
 * live ones, and ones another device removed recently (EC-2), except those
 * `signer` itself removed as the next-oldest (F3-5). */
export const olderDevices = (devices: readonly AccountDevice[], signer: AccountDevice, now: number): AccountDevice[] =>
  devices.filter(
    (d) =>
      d.deviceId !== signer.deviceId &&
      d.kind !== "cloud" &&
      d.signingKey !== undefined &&
      seniority(d) < seniority(signer) &&
      (d.revokedAt === undefined ||
        (!d.selfRevoked && d.inheritedBy !== signer.deviceId && now - d.revokedAt < RECENT_REMOVAL_MS))
  );

/** The live devices that can turn the lock on by themselves now: no older
 * device holds them back. Clients show the lock prompt only on these
 * (F3-5). */
export const lockCandidates = (devices: readonly AccountDevice[], now: number): string[] =>
  devices
    .filter((d) => d.revokedAt === undefined && d.kind !== "cloud" && d.signingKey !== undefined)
    .filter((d) => olderDevices(devices, d, now).length === 0)
    .map((d) => d.deviceId);

const quoted = (d: AccountDevice) => `“${d.name}”`;

/** The refusal for a device that older ones hold back: every one of them by
 * name (F3-5). */
const olderRefusal = (older: readonly AccountDevice[]): LockOutcome => {
  const live = older.filter((d) => d.revokedAt === undefined).sort((a, b) => seniority(a) - seniority(b));
  const removed = older.filter((d) => d.revokedAt !== undefined).sort((a, b) => seniority(a) - seniority(b));
  const parts: string[] = [];
  if (live.length > 0) {
    parts.push(`Turn on account lock from ${live.map(quoted).join(" or ")}: ${live.length === 1 ? "it was" : "they were"} on your account before this device.`);
  }
  if (removed.length > 0) {
    const days = Math.round(RECENT_REMOVAL_MS / (24 * 3600 * 1000));
    parts.push(
      `${removed.map(quoted).join(", ")} ${removed.length === 1 ? "was" : "were"} on your account before this device and removed recently. ` +
        `${removed.length === 1 ? "It counts" : "They count"} for ${days} days after removal; try again then.`
    );
  }
  return {
    status: 403,
    body: {
      error: "older_device_required",
      message: parts.join(" "),
      blockers: [...live, ...removed].map((d) => ({
        deviceId: d.deviceId,
        name: d.name,
        kind: d.kind,
        ...(d.revokedAt !== undefined ? { removedAt: d.revokedAt } : {})
      }))
    },
    changed: false
  };
};

export const setLock = async (directory: DeviceDirectory, userId: string, body: unknown, now: number): Promise<LockOutcome> => {
  const batch = parseBatch(body);
  if (!batch) return fail(400, "bad_request", "lock record required");
  const { lock: next, approvals } = batch;
  const current = directory.lock();
  if (current && next.seq <= current.seq) return fail(409, "stale_lock", "The account lock changed. Try again.");
  if (current?.enabled && next.generation < current.generation) return fail(409, "stale_lock", "The account lock changed. Try again.");
  // F3-3: one step at a time, so no record can use up the counters, and a
  // record that is off only turns off one that is on.
  if (next.seq !== (current?.seq ?? 0) + 1) return fail(400, "bad_request", "a lock record's seq is the current one plus one");
  if (next.generation > (current?.generation ?? 0) + 1) return fail(400, "bad_request", "a lock record's generation goes up by one at most");
  if (!next.enabled && !current?.enabled) return fail(409, "lock_off", "Account lock is already off.");
  // Turning it on again starts a new generation, so approvals from before don't come back.
  if (current && !current.enabled && next.enabled && next.generation <= current.generation) {
    return fail(400, "bad_request", "turning the lock on again needs a new generation");
  }
  const devices = directory.list();
  const signer = devices.find((d) => d.deviceId === next.by && d.revokedAt === undefined);
  if (!signer?.signingKey || !(await verifyB64(signer.signingKey, lockMessage(userId, next), next.sig))) {
    return fail(400, "bad_signature", "The lock’s signature doesn’t check out.");
  }
  if (current?.enabled && !(await approvedIds(userId, current, chain(devices))).has(next.by)) {
    return fail(403, "not_approved", "Only an approved device can change the account lock.");
  }
  if (next.enabled && !current?.enabled) {
    const older = olderDevices(devices, signer, now);
    if (older.length > 0) {
      const cosigner = batch.cosign && older.find((d) => d.deviceId === batch.cosign!.deviceId && d.revokedAt === undefined);
      const cosigned = !!cosigner?.signingKey && (await verifyB64(cosigner.signingKey, cosignMessage(userId, next), batch.cosign!.sig));
      if (!cosigned) return olderRefusal(older);
    }
  }
  // The approvals as they'd stand, then the new record's chain over them.
  const byId = new Map(devices.map((d) => [d.deviceId, d]));
  for (const { deviceId, approval } of approvals) {
    const d = byId.get(deviceId);
    if (!d || d.revokedAt !== undefined) return fail(404, "unknown_device", `No such device on this account: ${deviceId}.`);
    if (approval.generation !== next.generation) return fail(400, "bad_request", "approvals are for the new lock's generation");
    byId.set(deviceId, { ...d, approvedBy: approval });
  }
  const tentative = [...byId.values()];
  if (next.enabled) {
    const approved = await approvedIds(userId, next, chain(tentative));
    if (!approved.has(next.by)) return fail(400, "not_in_chain", "The device that turns the lock on must approve itself.");
    const missed = approvals.find((a) => !approved.has(a.deviceId));
    if (missed) return fail(400, "bad_signature", `The approval of ${missed.deviceId} doesn’t check out.`);
  }
  for (const { deviceId, approval } of approvals) directory.approve(deviceId, approval, now);
  directory.saveLock(next);
  return { status: 200, body: { lock: next, changed: true }, changed: true };
};

/** `POST /account/lock/decline {deviceId, sig}`: that device said not now to
 * the lock prompt. Signed by the device, so a token holder can't silence the
 * prompt on another one; rate-limited per account (F3-3). An unsigned one
 * (from an app before this) changes nothing: the prompt comes back. */
export const declineLock = async (directory: DeviceDirectory, userId: string, body: unknown, now: number): Promise<LockOutcome> => {
  const b = (typeof body === "object" && body !== null ? body : {}) as Record<string, unknown>;
  const deviceId = typeof b.deviceId === "string" && ID_RE.test(b.deviceId) ? b.deviceId : undefined;
  const sig = typeof b.sig === "string" && SIG_RE.test(b.sig) ? b.sig : undefined;
  if (!deviceId || !sig) return { status: 200, body: { ok: true, recorded: false }, changed: false };
  const device = directory.get(deviceId);
  if (!device || device.revokedAt !== undefined || !device.signingKey) return fail(404, "unknown_device", "No such device on this account.");
  if (!(await verifyB64(device.signingKey, declineMessage(userId, deviceId), sig))) {
    return fail(400, "bad_signature", "The answer’s signature doesn’t check out.");
  }
  if (!directory.allowChange("decline", now)) return fail(429, "too_many_changes", "Too many changes to this account. Try again later.");
  directory.declineLock(deviceId, now);
  return { status: 200, body: { ok: true, recorded: true }, changed: false };
};
