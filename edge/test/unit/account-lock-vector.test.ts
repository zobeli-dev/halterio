// The cross-language account lock vector (crates/remote/tests/vectors/account-lock.json,
// written by crates/remote account_lock.rs; the web app checks it too): the edge builds the
// same messages, accepts the same signatures and approves the same devices.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  approvalMessage,
  approvedIds,
  cosignMessage,
  declineMessage,
  lockMessage,
  parseApproval,
  parseLockRecord,
  revocationMessage,
  verifyB64,
  type ChainEntry,
  type LockRecord
} from "../../src/account-lock";

interface Vector {
  userId: string;
  entries: (ChainEntry & { revoked: boolean })[];
  lock: LockRecord;
  lockMessage: string;
  approved: string[];
  approvalMessages: Record<string, string>;
  readmit: { subject: ChainEntry; message: string; approval: { deviceId: string; generation: number; sig: string } };
  revocation: { deviceId: string; admission: number; by: string; message: string; sig: string };
  cosign: { message: string; sig: string };
  decline: { deviceId: string; message: string; sig: string };
}

const vector = JSON.parse(
  readFileSync(join(__dirname, "../../../crates/remote/tests/vectors/account-lock.json"), "utf8")
) as Vector;
// Rust's `revoked: bool` is the directory's `revokedAt`.
const entries: ChainEntry[] = vector.entries.map(({ revoked, ...e }) => ({ ...e, ...(revoked ? { revokedAt: 1 } : {}) }));
const keyOf = (id: string) => entries.find((e) => e.deviceId === id)?.signingKey;

describe("the account lock vector", () => {
  it("has the messages the edge builds", () => {
    expect(lockMessage(vector.userId, vector.lock)).toBe(vector.lockMessage);
    for (const e of entries) {
      if (!e.approvedBy) continue;
      expect(approvalMessage(vector.userId, e.approvedBy.generation, e.approvedBy.deviceId, e)).toBe(vector.approvalMessages[e.deviceId]);
    }
    expect(approvalMessage(vector.userId, 2, "mac", vector.readmit.subject)).toBe(vector.readmit.message);
    const r = vector.revocation;
    expect(revocationMessage(vector.userId, r.deviceId, r.admission, r.by)).toBe(r.message);
    expect(cosignMessage(vector.userId, vector.lock)).toBe(vector.cosign.message);
    expect(declineMessage(vector.userId, vector.decline.deviceId)).toBe(vector.decline.message);
  });

  it("checks co-signatures and declines under their own domains", async () => {
    expect(await verifyB64(keyOf("mac")!, vector.cosign.message, vector.cosign.sig)).toBe(true);
    expect(await verifyB64(keyOf("mac")!, vector.lockMessage, vector.cosign.sig)).toBe(false);
    expect(await verifyB64(keyOf("phone")!, vector.decline.message, vector.decline.sig)).toBe(true);
  });

  it("has signatures the edge accepts, for that user only", async () => {
    expect(await verifyB64(keyOf("mac")!, vector.lockMessage, vector.lock.sig)).toBe(true);
    expect(await verifyB64(keyOf("mac")!, lockMessage("someone-else", vector.lock), vector.lock.sig)).toBe(false);
    expect(await verifyB64(keyOf("mac")!, vector.revocation.message, vector.revocation.sig)).toBe(true);
    expect(await verifyB64(keyOf("mac")!, vector.readmit.message, vector.readmit.approval.sig)).toBe(true);
    // The re-admission's approval isn't the first admission's.
    const phone = entries.find((e) => e.deviceId === "phone")!;
    expect(phone.approvedBy!.sig).not.toBe(vector.readmit.approval.sig);
    expect(parseLockRecord(vector.lock)).toEqual(vector.lock);
    expect(parseApproval(phone.approvedBy)).toEqual(phone.approvedBy);
  });

  it("approves the same devices", async () => {
    expect([...(await approvedIds(vector.userId, vector.lock, entries))].sort()).toEqual(vector.approved);
    expect([...(await approvedIds("someone-else", vector.lock, entries))]).toEqual([]);
    expect([...(await approvedIds(vector.userId, { ...vector.lock, enabled: false }, entries))]).toEqual([]);
    // Another root, without its own approval, approves nothing.
    expect([...(await approvedIds(vector.userId, { ...vector.lock, rootDeviceId: "phone" }, entries))]).toEqual([]);
  });
});
