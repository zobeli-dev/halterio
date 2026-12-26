import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  approvalMessage,
  declineMessage,
  approvedIds,
  displayRecoveryCode,
  joinCode,
  lockMessage,
  lockSigned,
  parseRecoveryCode,
  recoveryKey,
  revocationMessage,
  verifyB64,
  type ChainEntry,
  type LockRecord,
} from "./account-lock";

/** Written by crates/remote (account_lock.rs `account_lock_vectors`); the edge checks the same one. */
const VECTOR = JSON.parse(readFileSync(join(import.meta.dir, "../../../../../crates/remote/tests/vectors/account-lock.json"), "utf8")) as {
  userId: string;
  entries: ChainEntry[];
  lock: LockRecord;
  lockMessage: string;
  approved: string[];
  approvalMessages: Record<string, string>;
  readmit: { subject: ChainEntry; message: string; approval: { sig: string } };
  revocation: { deviceId: string; admission: number; by: string; message: string; sig: string };
  decline: { deviceId: string; message: string; sig: string };
  joinCodes: Record<string, string>;
  recovery: { code: string; typed: string; publicKey: string };
};
const keyOf = (id: string) => VECTOR.entries.find((e) => e.deviceId === id)!.signingKey!;

describe("account lock, as the Rust side and the edge make it", () => {
  test("messages match the vector", () => {
    expect(lockMessage(VECTOR.userId, VECTOR.lock)).toBe(VECTOR.lockMessage);
    for (const e of VECTOR.entries) {
      if (!e.approvedBy) continue;
      expect(approvalMessage(VECTOR.userId, e.approvedBy.generation, e.approvedBy.deviceId, e)).toBe(VECTOR.approvalMessages[e.deviceId]!);
    }
    expect(approvalMessage(VECTOR.userId, 2, "mac", VECTOR.readmit.subject)).toBe(VECTOR.readmit.message);
    const r = VECTOR.revocation;
    expect(revocationMessage(VECTOR.userId, r.deviceId, r.admission, r.by)).toBe(r.message);
    expect(declineMessage(VECTOR.userId, VECTOR.decline.deviceId)).toBe(VECTOR.decline.message);
  });

  test("signatures verify, for that user only", async () => {
    expect(await verifyB64(keyOf("mac"), VECTOR.lockMessage, VECTOR.lock.sig)).toBe(true);
    expect(await verifyB64(keyOf("mac"), lockMessage("someone-else", VECTOR.lock), VECTOR.lock.sig)).toBe(false);
    expect(await verifyB64(keyOf("mac"), VECTOR.revocation.message, VECTOR.revocation.sig)).toBe(true);
    expect(await lockSigned(VECTOR.userId, VECTOR.lock, VECTOR.entries)).toBe(true);
    expect(await lockSigned(VECTOR.userId, { ...VECTOR.lock, enabled: false }, VECTOR.entries)).toBe(false);
  });

  test("the chain approves the same devices", async () => {
    expect([...(await approvedIds(VECTOR.userId, VECTOR.lock, VECTOR.entries))].sort()).toEqual(VECTOR.approved);
    expect((await approvedIds("someone-else", VECTOR.lock, VECTOR.entries)).size).toBe(0);
  });

  test("join codes match", () => {
    for (const e of VECTOR.entries) expect(joinCode(e)).toBe(VECTOR.joinCodes[e.deviceId]!);
  });

  test("a typed recovery code gives the lock's recovery key", async () => {
    const parsed = parseRecoveryCode(VECTOR.recovery.typed);
    expect(parsed).toBeDefined();
    expect(displayRecoveryCode(parsed!)).toBe(VECTOR.recovery.code);
    const key = await recoveryKey(parsed!);
    expect(key.publicKey).toBe(VECTOR.recovery.publicKey);
    expect(key.publicKey).toBe(VECTOR.lock.recoveryKey!);
    // Its signature over the laptop's approval is the one the vector's chain accepts.
    const laptop = VECTOR.entries.find((e) => e.deviceId === "laptop")!;
    const sig = await key.sign(approvalMessage(VECTOR.userId, 2, "recovery", laptop));
    expect(sig).toBe(laptop.approvedBy!.sig);
    expect(parseRecoveryCode("nope")).toBeUndefined();
    // Pasted on Windows, or from a note that typeset the dashes.
    const pasted = ` ${VECTOR.recovery.code.replaceAll("-", "\u2013").replace("\u2013", "\u00a0")}\r\n`;
    expect(parseRecoveryCode(pasted)).toBe(parsed!);
  });
});
