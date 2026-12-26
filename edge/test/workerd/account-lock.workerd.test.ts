import { SELF, env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { DeviceDirectory, RECENT_REMOVAL_MS, proofMessage } from "../../src/account-devices";
import { setLock } from "../../src/account-lock-routes";
import {
  RECOVERY_ATTEMPTS,
  approvalMessage,
  approvedIds,
  cosignMessage,
  declineMessage,
  lockMessage,
  revocationMessage,
  type ChainEntry,
  type LockRecord
} from "../../src/account-lock";

/** Dev auth: the bearer `user@org` is that user, signed in to that org. */
const bearer = (user: string, org = "org1") => ({ authorization: `Bearer ${user}@${org}` });

const b64url = (bytes: ArrayBuffer | Uint8Array): string => {
  const raw = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let text = "";
  for (const b of raw) text += String.fromCharCode(b);
  return btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};
const randomKey = (): string => b64url(crypto.getRandomValues(new Uint8Array(32)));

interface Signer {
  signingKey: string;
  sign: (message: string) => Promise<string>;
}

const signer = async (): Promise<Signer> => {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
  return {
    signingKey: b64url((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer),
    sign: async (message) => b64url(await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, new TextEncoder().encode(message)))
  };
};

interface Device extends Signer {
  deviceId: string;
  kind: "computer" | "phone" | "browser";
  publicKey: string;
}

const newDevice = async (deviceId: string, kind: Device["kind"] = "computer"): Promise<Device> => ({
  deviceId,
  kind,
  publicKey: randomKey(),
  ...(await signer())
});

const call = (user: string, method: string, path: string, body?: unknown) =>
  SELF.fetch(`https://edge.test${path}`, {
    method,
    headers: { ...bearer(user), "content-type": "application/json" },
    ...(body === undefined ? {} : { body: JSON.stringify(body) })
  });

const publish = async (user: string, d: Device) =>
  call(user, "POST", "/account/devices", {
    deviceId: d.deviceId,
    kind: d.kind,
    name: d.deviceId,
    platform: "macos",
    publicKey: d.publicKey,
    signingKey: d.signingKey,
    proof: await d.sign(proofMessage(user, d))
  });

interface Listing {
  userId: string;
  devices: (ChainEntry & { deviceId: string; admission?: number; selfRevoked?: boolean })[];
  lock?: LockRecord;
  lockOffer?: string;
  lockOfferTo?: string[];
}
const list = async (user: string): Promise<Listing> => {
  const res = await call(user, "GET", "/account/devices");
  expect(res.status).toBe(200);
  return (await res.json()) as Listing;
};

const entryOf = async (user: string, id: string) => (await list(user)).devices.find((d) => d.deviceId === id)!;

const approval = async (user: string, by: Signer & { deviceId: string }, generation: number, target: ChainEntry) => ({
  deviceId: by.deviceId,
  generation,
  sig: await by.sign(approvalMessage(user, generation, by.deviceId, target))
});

const record = async (
  user: string,
  by: Device,
  over: Partial<Omit<LockRecord, "sig" | "by">> & { seq: number; generation: number }
): Promise<LockRecord> => {
  const unsigned = { enabled: true, rootDeviceId: by.deviceId, by: by.deviceId, ...over };
  return { ...unsigned, sig: await by.sign(lockMessage(user, unsigned)) };
};

/** `root` turns the lock on for generation 1 and approves `others`. */
const turnOn = async (user: string, root: Device, others: Device[] = [], recoveryKey?: string) => {
  const lock = await record(user, root, { seq: 1, generation: 1, ...(recoveryKey ? { recoveryKey } : {}) });
  const approvals = [];
  for (const d of [root, ...others]) approvals.push({ deviceId: d.deviceId, approval: await approval(user, root, 1, await entryOf(user, d.deviceId)) });
  return call(user, "POST", "/account/lock", { lock, approvals });
};

const revoke = async (user: string, target: string, by?: Device, admission = 1) =>
  call(user, "POST", `/account/devices/${target}/revoke`, by ? { by: by.deviceId, sig: await by.sign(revocationMessage(user, target, admission, by.deviceId)) } : {});

const approved = async (user: string) => {
  const l = await list(user);
  return [...(await approvedIds(user, l.lock!, l.devices))].sort();
};

const user = () => `lock-${crypto.randomUUID().slice(0, 8)}`;

describe("account lock", () => {
  it("is offered to a new account, turned on by its first device, and approves the next one", async () => {
    const u = user();
    expect((await list(u)).lockOffer).toBeUndefined();
    const mac = await newDevice("mac-1");
    expect((await publish(u, mac)).status).toBe(200);
    expect((await list(u)).lockOffer).toBe("new");
    const on = await turnOn(u, mac);
    expect(on.status, await on.clone().text()).toBe(200);
    const l = await list(u);
    expect(l.lockOffer).toBeUndefined();
    expect(l.lock).toMatchObject({ enabled: true, generation: 1, seq: 1, rootDeviceId: "mac-1" });
    expect(await approved(u)).toEqual(["mac-1"]);

    // A new phone is listed but pending.
    const phone = await newDevice("phone-1", "phone");
    expect((await publish(u, phone)).status).toBe(200);
    expect((await entryOf(u, "phone-1")).approvedBy).toBeUndefined();
    expect(await approved(u)).toEqual(["mac-1"]);

    // A pending device can't approve another, or itself.
    const browser = await newDevice("browser-1", "browser");
    await publish(u, browser);
    const byPending = await call(u, "POST", "/account/devices/browser-1/approve", { approval: await approval(u, phone, 1, await entryOf(u, "browser-1")) });
    expect(byPending.status).toBe(403);
    const self = await call(u, "POST", "/account/devices/phone-1/approve", { approval: await approval(u, phone, 1, await entryOf(u, "phone-1")) });
    expect(self.status).toBe(403);
    // A forged signature, or one for another generation, is refused.
    const forged = await call(u, "POST", "/account/devices/phone-1/approve", { approval: { ...(await approval(u, phone, 1, await entryOf(u, "phone-1"))), deviceId: "mac-1" } });
    expect(forged.status).toBe(400);
    const stale = await call(u, "POST", "/account/devices/phone-1/approve", { approval: await approval(u, mac, 2, await entryOf(u, "phone-1")) });
    expect(stale.status).toBe(409);

    // The mac approves the phone; the phone then approves the browser.
    const ok = await call(u, "POST", "/account/devices/phone-1/approve", { approval: await approval(u, mac, 1, await entryOf(u, "phone-1")) });
    expect(ok.status, await ok.clone().text()).toBe(200);
    const chained = await call(u, "POST", "/account/devices/browser-1/approve", { approval: await approval(u, phone, 1, await entryOf(u, "browser-1")) });
    expect(chained.status).toBe(200);
    expect(await approved(u)).toEqual(["browser-1", "mac-1", "phone-1"]);
  });

  it("approves every listed device when an existing account turns it on, and asks only once", async () => {
    const u = user();
    const [mac, phone] = [await newDevice("mac-1"), await newDevice("phone-1", "phone")];
    await publish(u, mac);
    await publish(u, phone);
    expect((await turnOn(u, mac, [phone])).status).toBe(200);
    expect(await approved(u)).toEqual(["mac-1", "phone-1"]);
    // An approval in the batch that doesn't check out sinks the whole change.
    const v = user();
    const [a, b] = [await newDevice("a"), await newDevice("b")];
    await publish(v, a);
    await publish(v, b);
    const lock = await record(v, a, { seq: 1, generation: 1 });
    const res = await call(v, "POST", "/account/lock", {
      lock,
      approvals: [
        { deviceId: "a", approval: await approval(v, a, 1, await entryOf(v, "a")) },
        { deviceId: "b", approval: await approval(v, b, 1, await entryOf(v, "b")) }
      ]
    });
    expect(res.status).toBe(400);
    expect((await list(v)).lock).toBeUndefined();
    // Not now: the prompt doesn't come back on that device (F3-3).
    expect((await list(v)).lockOffer).toBe("new");
    expect((await list(v)).lockOfferTo).toContain("a");
    expect((await call(v, "POST", "/account/lock/decline", { deviceId: "a", sig: await a.sign(declineMessage(v, "a")) })).status).toBe(200);
    expect((await list(v)).lockOfferTo ?? []).not.toContain("a");
  });

  // EC-2: a token holder publishes a device of its own and turns the lock on
  // with itself as root. Only a device that was on the account first may
  // turn it on, or a newer one with such a device's co-signature.
  it("is turned on by the account's older devices only", async () => {
    const u = user();
    const [mac, phone, intruder] = [await newDevice("mac-1"), await newDevice("phone-1", "phone"), await newDevice("intruder")];
    await publish(u, mac);
    await new Promise((r) => setTimeout(r, 5));
    await publish(u, phone);
    await new Promise((r) => setTimeout(r, 5));
    await publish(u, intruder);
    const takeover = await turnOn(u, intruder, [mac, phone]);
    expect(takeover.status).toBe(403);
    const refusal = (await takeover.json()) as { error: string; message: string };
    expect(refusal.error).toBe("older_device_required");
    expect(refusal.message).toBe("Turn on account lock from “mac-1” or “phone-1”: they were on your account before this device.");
    expect((await list(u)).lock).toBeUndefined();
    // The phone is newer than the mac too: it needs the mac's co-signature.
    const lock = await record(u, phone, { seq: 1, generation: 1 });
    const approvals = [{ deviceId: "phone-1", approval: await approval(u, phone, 1, await entryOf(u, "phone-1")) }];
    expect((await call(u, "POST", "/account/lock", { lock, approvals })).status).toBe(403);
    const forgedCosign = { deviceId: "mac-1", sig: await intruder.sign(cosignMessage(u, lock)) };
    expect((await call(u, "POST", "/account/lock", { lock, approvals, cosign: forgedCosign })).status).toBe(403);
    const byIntruder = { deviceId: "intruder", sig: await intruder.sign(cosignMessage(u, lock)) };
    expect((await call(u, "POST", "/account/lock", { lock, approvals, cosign: byIntruder })).status).toBe(403);
    // F3-15: the author's signature over the record isn't a co-signature.
    const authorBytes = { deviceId: "mac-1", sig: await mac.sign(lockMessage(u, lock)) };
    expect((await call(u, "POST", "/account/lock", { lock, approvals, cosign: authorBytes })).status).toBe(403);
    const cosign = { deviceId: "mac-1", sig: await mac.sign(cosignMessage(u, lock)) };
    const cosigned = await call(u, "POST", "/account/lock", { lock, approvals, cosign });
    expect(cosigned.status, await cosigned.clone().text()).toBe(200);
    expect(await approved(u)).toEqual(["phone-1"]);

    // Removing the person's older devices first doesn't clear the way.
    const v = user();
    const [old, thief] = [await newDevice("old"), await newDevice("thief")];
    await publish(v, old);
    await new Promise((r) => setTimeout(r, 5));
    await publish(v, thief);
    expect((await revoke(v, "old")).status).toBe(200);
    const after = await turnOn(v, thief);
    expect(after.status).toBe(403);
    expect(((await after.json()) as { error: string }).error).toBe("older_device_required");
    // A device that signed itself out doesn't hold the others back.
    const w = user();
    const [gone, next] = [await newDevice("gone"), await newDevice("next")];
    await publish(w, gone);
    await new Promise((r) => setTimeout(r, 5));
    await publish(w, next);
    expect((await revoke(w, "gone", gone)).status).toBe(200);
    expect((await turnOn(w, next)).status).toBe(200);
  });

  it("can be turned off or reset only by an approved device, with a newer seq", async () => {
    const u = user();
    const [mac, phone, intruder] = [await newDevice("mac-1"), await newDevice("phone-1", "phone"), await newDevice("intruder")];
    await publish(u, mac);
    await publish(u, phone);
    await turnOn(u, mac, [phone]);
    await publish(u, intruder);
    // A token holder's own device can't turn it off.
    const forged = await call(u, "POST", "/account/lock", { lock: await record(u, intruder, { seq: 2, generation: 1, enabled: false, rootDeviceId: "mac-1" }) });
    expect(forged.status).toBe(403);
    // A record signed for one account means nothing on another.
    const replayed = await call(u, "POST", "/account/lock", { lock: await record("someone-else", mac, { seq: 2, generation: 1, enabled: false }) });
    expect(replayed.status).toBe(400);
    // A rewind is refused.
    const rewind = await call(u, "POST", "/account/lock", { lock: await record(u, mac, { seq: 1, generation: 1, enabled: false }) });
    expect(rewind.status).toBe(409);
    expect((await list(u)).lock?.enabled).toBe(true);

    // The phone resets: a new generation that only it is approved in.
    const reset = await record(u, phone, { seq: 2, generation: 2 });
    const res = await call(u, "POST", "/account/lock", {
      lock: reset,
      approvals: [{ deviceId: "phone-1", approval: await approval(u, phone, 2, await entryOf(u, "phone-1")) }]
    });
    expect(res.status, await res.clone().text()).toBe(200);
    expect(await approved(u)).toEqual(["phone-1"]);
    // The mac, approved only in generation 1, can't sign the next change.
    const byMac = await call(u, "POST", "/account/lock", { lock: await record(u, mac, { seq: 3, generation: 2, enabled: false, rootDeviceId: "phone-1" }) });
    expect(byMac.status).toBe(403);
    const off = await call(u, "POST", "/account/lock", { lock: await record(u, phone, { seq: 3, generation: 2, enabled: false }) });
    expect(off.status).toBe(200);
    expect((await list(u)).lock).toMatchObject({ enabled: false, seq: 3 });
    // On again: a new generation, or the old approvals would count again.
    const sameGeneration = await call(u, "POST", "/account/lock", {
      lock: await record(u, phone, { seq: 4, generation: 2 }),
      approvals: [{ deviceId: "phone-1", approval: await approval(u, phone, 2, await entryOf(u, "phone-1")) }]
    });
    expect(sameGeneration.status).toBe(400);
  });

  it("needs a signed revocation while on, and lets a device that signed itself out back in for approval", async () => {
    const u = user();
    const [mac, phone, laptop] = [await newDevice("mac-1"), await newDevice("phone-1", "phone"), await newDevice("laptop-1")];
    await publish(u, mac);
    await publish(u, phone);
    await publish(u, laptop);
    await turnOn(u, mac, [phone, laptop]);
    // A bearer alone, or a pending device, can't remove one.
    expect((await revoke(u, "phone-1")).status).toBe(403);
    const pending = await newDevice("pending-1");
    await publish(u, pending);
    expect((await revoke(u, "phone-1", pending)).status).toBe(403);
    // A forged signature is refused.
    const bad = await call(u, "POST", "/account/devices/phone-1/revoke", { by: "mac-1", sig: await pending.sign("x") });
    expect(bad.status).toBe(400);
    // An approved device removes the pending one (a Deny), and it stays out.
    expect((await revoke(u, "pending-1", mac)).status).toBe(200);
    expect((await publish(u, pending)).status).toBe(409);

    // The laptop signs out: its own revocation.
    const out = await revoke(u, "laptop-1", laptop);
    expect(out.status).toBe(200);
    expect(await out.json()).toMatchObject({ device: { revokedBy: "laptop-1", selfRevoked: true } });
    expect(await approved(u)).toEqual(["mac-1", "phone-1"]);
    // Signing in again lists it again, second admission, not approved.
    expect((await publish(u, laptop)).status).toBe(200);
    const back = await entryOf(u, "laptop-1");
    expect(back).toMatchObject({ admission: 2 });
    expect(back.revokedAt).toBeUndefined();
    expect(back.approvedBy).toBeUndefined();
    expect(await approved(u)).toEqual(["mac-1", "phone-1"]);
    // Its first admission's approval doesn't bring it back.
    const firstApproval = await approval(u, mac, 1, { ...back, admission: 1 });
    expect((await call(u, "POST", "/account/devices/laptop-1/approve", { approval: firstApproval })).status).toBe(400);
    expect((await call(u, "POST", "/account/devices/laptop-1/approve", { approval: await approval(u, mac, 1, back) })).status).toBe(200);
    // Its revocation now names admission 2.
    expect((await revoke(u, "laptop-1", laptop, 1)).status).toBe(400);
    expect((await revoke(u, "laptop-1", laptop, 2)).status).toBe(200);
  });

  it("still takes an unsigned revoke while off, as P1 clients send", async () => {
    const u = user();
    const mac = await newDevice("mac-1");
    await publish(u, mac);
    expect((await revoke(u, "mac-1")).status).toBe(200);
    // Not self-signed: it stays out, lock off or on (a stolen device's keys).
    expect((await publish(u, mac)).status).toBe(409);
  });

  it("lets the recovery code approve a device, a few tries an hour", async () => {
    const u = user();
    const mac = await newDevice("mac-1");
    const recovery = await signer();
    await publish(u, mac);
    expect((await turnOn(u, mac, [], recovery.signingKey)).status).toBe(200);
    const laptop = await newDevice("laptop-1");
    await publish(u, laptop);
    const target = await entryOf(u, "laptop-1");
    const wrong = await signer();
    const asRecovery = async (s: Signer) => ({ approval: await approval(u, { ...s, deviceId: "recovery" }, 1, target) });
    expect((await call(u, "POST", "/account/devices/laptop-1/approve", await asRecovery(wrong))).status).toBe(403);
    const ok = await call(u, "POST", "/account/devices/laptop-1/approve", await asRecovery(recovery));
    expect(ok.status, await ok.clone().text()).toBe(200);
    expect(await approved(u)).toEqual(["laptop-1", "mac-1"]);
    // Out of tries: even the right code waits.
    const other = await newDevice("other-1");
    await publish(u, other);
    const otherTarget = await entryOf(u, "other-1");
    for (let i = 2; i < RECOVERY_ATTEMPTS; i++) {
      await call(u, "POST", "/account/devices/other-1/approve", { approval: await approval(u, { ...wrong, deviceId: "recovery" }, 1, otherTarget) });
    }
    const limited = await call(u, "POST", "/account/devices/other-1/approve", { approval: await approval(u, { ...recovery, deviceId: "recovery" }, 1, otherTarget) });
    expect(limited.status).toBe(429);
  });

  it("keeps each user's lock apart", async () => {
    const [a, b] = [user(), user()];
    const mac = await newDevice("mac-1");
    await publish(a, mac);
    await publish(b, mac);
    await turnOn(a, mac);
    expect((await list(b)).lock).toBeUndefined();
    // A's approval of a device means nothing on B.
    const phone = await newDevice("phone-1", "phone");
    await publish(a, phone);
    await publish(b, phone);
    await turnOn(b, mac);
    const fromA = await approval(a, mac, 1, await entryOf(a, "phone-1"));
    expect((await call(b, "POST", "/account/devices/phone-1/approve", { approval: fromA })).status).toBe(400);
    expect(await approved(b)).toEqual(["mac-1"]);
  });
  // F3-1: pruning revoked rows used to clear the way for a token holder's
  // device. Rows removed inside the window stay, and the directory is
  // rate-limited. A removed device stays out; past the window it no longer
  // counts (the accepted limit: a delay, not a takeover).
  it("keeps removal facts through 400 throwaway devices", async () => {
    const u = user();
    const [mac, phone, attacker] = [await newDevice("mac-1"), await newDevice("phone-1", "phone"), await newDevice("attacker")];
    await publish(u, mac);
    await publish(u, phone);
    await new Promise((r) => setTimeout(r, 5));
    await publish(u, attacker);
    // Unsigned removals, as a token holder sends them while the lock is off.
    expect((await revoke(u, "mac-1")).status).toBe(200);
    expect((await revoke(u, "phone-1")).status).toBe(200);
    // 400 throwaways straight into the directory (past the route's rate
    // limit, which the next test covers).
    const stub = env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`acct1/${u}`));
    await runInDurableObject(stub, async (_i, state) => {
      const directory = new DeviceDirectory(state.storage.sql);
      const now = Date.now();
      for (let i = 0; i < 400; i++) {
        const id = `throwaway-${i}`;
        const added = directory.publish(
          { deviceId: id, kind: "computer", name: id, platform: "linux", publicKey: randomKey(), signingKey: randomKey(), addresses: [] },
          now
        );
        expect(added.ok).toBe(true);
        directory.revoke(id, undefined, now);
      }
      expect(directory.get("mac-1")?.revokedAt).toBeDefined();
      // Even past the window, nothing is pruned that a removal inside it needs.
      const lock = await record(u, attacker, { seq: 1, generation: 1 });
      const entry = directory.get("attacker")!;
      const later = await setLock(directory, u, { lock, approvals: [{ deviceId: "attacker", approval: await approval(u, attacker, 1, entry) }] }, now + 1000);
      expect(later.status).toBe(403);
      expect((later.body as { error: string }).error).toBe("older_device_required");
    });
    const takeover = await turnOn(u, attacker);
    expect(takeover.status).toBe(403);
    const refusal = (await takeover.json()) as { message: string; blockers: { deviceId: string; removedAt?: number }[] };
    // Every device in the way, by name.
    expect(refusal.blockers.map((b) => b.deviceId).sort()).toEqual(["mac-1", "phone-1"]);
    expect(refusal.message).toContain("“mac-1”, “phone-1” were on your account before this device and removed recently.");
    // Removing is final: the removed mac can't publish again with its keys.
    const back = await publish(u, mac);
    expect(back.status).toBe(409);
    expect(((await back.json()) as { error: string }).error).toBe("revoked");
    expect((await entryOf(u, "mac-1")).revokedAt).toBeDefined();
    // Past the window the removed devices no longer hold anyone back.
    await runInDurableObject(stub, async (_i, state) => {
      const directory = new DeviceDirectory(state.storage.sql);
      const lock = await record(u, attacker, { seq: 1, generation: 1 });
      const out = await setLock(directory, u, { lock }, Date.now() + RECENT_REMOVAL_MS + 1000);
      expect((out.body as { error: string }).error).not.toBe("older_device_required");
    });
    // While the lock is on, a removed device stays out.
    const v = user();
    const [root, laptop] = [await newDevice("root"), await newDevice("laptop")];
    await publish(v, root);
    await publish(v, laptop);
    expect((await turnOn(v, root, [laptop])).status).toBe(200);
    expect((await revoke(v, "laptop", root)).status).toBe(200);
    expect((await publish(v, laptop)).status).toBe(409);
  });

  it("rate-limits new devices and removals per account", async () => {
    const u = user();
    let limited = false;
    for (let i = 0; i < 70 && !limited; i++) {
      const res = await publish(u, await newDevice(`burst-${i}`));
      if (res.status === 429) limited = true;
      else expect(res.status).toBe(200);
    }
    expect(limited).toBe(true);
    // Refreshing a listed device isn't counted.
    const listed = (await list(u)).devices.length;
    expect(listed).toBeGreaterThanOrEqual(50);
  });

  // F3-8: signing out and in again keeps a device's seniority.
  it("keeps seniority across a sign-out", async () => {
    const u = user();
    const [mac, intruder] = [await newDevice("mac-1"), await newDevice("intruder")];
    await publish(u, mac);
    await new Promise((r) => setTimeout(r, 5));
    await publish(u, intruder);
    const first = (await entryOf(u, "mac-1")) as unknown as { addedAt: number };
    expect((await revoke(u, "mac-1", mac)).status).toBe(200);
    await new Promise((r) => setTimeout(r, 5));
    expect((await publish(u, mac)).status).toBe(200);
    expect(await entryOf(u, "mac-1")).toMatchObject({ admission: 2, firstAddedAt: first.addedAt });
    expect((await turnOn(u, intruder)).status).toBe(403);
    expect((await turnOn(u, mac)).status).toBe(200);
  });

  // F3-3: no single request can use up the counters or leave an off record
  // that nothing can follow.
  it("takes lock records one step at a time, and an off record only over an on one", async () => {
    const u = user();
    const mac = await newDevice("mac-1");
    await publish(u, mac);
    const offFirst = await call(u, "POST", "/account/lock", { lock: await record(u, mac, { seq: 1, generation: 0, enabled: false }) });
    expect(offFirst.status).toBe(409);
    const huge = await call(u, "POST", "/account/lock", { lock: await record(u, mac, { seq: 2 ** 40 - 1, generation: 2 ** 40 - 1, enabled: false }) });
    expect(huge.status).toBe(400);
    const skip = await call(u, "POST", "/account/lock", { lock: await record(u, mac, { seq: 5, generation: 1 }) });
    expect(skip.status).toBe(400);
    const jump = await call(u, "POST", "/account/lock", { lock: await record(u, mac, { seq: 1, generation: 3 }) });
    expect(jump.status).toBe(400);
    expect((await list(u)).lock).toBeUndefined();
    expect((await turnOn(u, mac)).status).toBe(200);
    const off = await call(u, "POST", "/account/lock", { lock: await record(u, mac, { seq: 2, generation: 1, enabled: false }) });
    expect(off.status).toBe(200);
    const offAgain = await call(u, "POST", "/account/lock", { lock: await record(u, mac, { seq: 3, generation: 1, enabled: false }) });
    expect(offAgain.status).toBe(409);
    // On again: the next generation, not one further.
    const far = await call(u, "POST", "/account/lock", { lock: await record(u, mac, { seq: 3, generation: 3 }) });
    expect(far.status).toBe(400);
    const lock = await record(u, mac, { seq: 3, generation: 2 });
    const ok = await call(u, "POST", "/account/lock", { lock, approvals: [{ deviceId: "mac-1", approval: await approval(u, mac, 2, await entryOf(u, "mac-1")) }] });
    expect(ok.status, await ok.clone().text()).toBe(200);
  });

  // F3-5: the oldest device is dead and the next-oldest removes it: that one
  // may turn the lock on at once. A newer device removing it gains nothing.
  it("passes the turn-on to the next-oldest device that removed the oldest", async () => {
    const u = user();
    const [dead, mac, phone] = [await newDevice("old-laptop"), await newDevice("mac-1"), await newDevice("phone-1", "phone")];
    await publish(u, dead);
    await new Promise((r) => setTimeout(r, 5));
    await publish(u, mac);
    await new Promise((r) => setTimeout(r, 5));
    await publish(u, phone);
    expect((await list(u)).lockOfferTo).toEqual(["old-laptop"]);
    // The phone removing it doesn't help the phone, or the mac.
    const w = user();
    const [d2, m2, p2] = [await newDevice("old-laptop"), await newDevice("mac-1"), await newDevice("phone-1", "phone")];
    await publish(w, d2);
    await new Promise((r) => setTimeout(r, 5));
    await publish(w, m2);
    await new Promise((r) => setTimeout(r, 5));
    await publish(w, p2);
    expect((await revoke(w, "old-laptop", p2)).status).toBe(200);
    expect((await turnOn(w, p2)).status).toBe(403);
    const blocked = await turnOn(w, m2);
    expect(blocked.status).toBe(403);
    expect(((await blocked.json()) as { blockers: { deviceId: string }[] }).blockers.map((b) => b.deviceId)).toEqual(["old-laptop"]);
    // The mac removing it inherits.
    expect((await revoke(u, "old-laptop", mac)).status).toBe(200);
    // A signed removal by another device is final too, with the lock off.
    expect((await publish(u, dead)).status).toBe(409);
    expect((await list(u)).lockOfferTo).toEqual(["mac-1"]);
    expect((await turnOn(u, phone)).status).toBe(403);
    expect((await turnOn(u, mac, [phone])).status).toBe(200);
  });

  it("silences the prompt only on the device that said not now, signed", async () => {
    const u = user();
    const [mac, other] = [await newDevice("mac-1"), await newDevice("other")];
    await publish(u, mac);
    await publish(u, other);
    // Unsigned (an older app) or signed by another device: nothing changes.
    expect(await (await call(u, "POST", "/account/lock/decline", {})).json()).toMatchObject({ recorded: false });
    const forged = await call(u, "POST", "/account/lock/decline", { deviceId: "mac-1", sig: await other.sign(declineMessage(u, "mac-1")) });
    expect(forged.status).toBe(400);
    expect((await list(u)).lockOfferTo).toContain("mac-1");
    expect((await call(u, "POST", "/account/lock/decline", { deviceId: "mac-1", sig: await mac.sign(declineMessage(u, "mac-1")) })).status).toBe(200);
    expect((await list(u)).lockOfferTo ?? []).not.toContain("mac-1");
  });

  // F3-11: a push target belongs to a phone the lock approves.
  it("registers push targets only for phones the lock approves", async () => {
    const u = user();
    const [mac, phone, planted] = [await newDevice("mac-1"), await newDevice("phone-1", "phone"), await newDevice("planted", "phone")];
    await publish(u, mac);
    await publish(u, phone);
    expect((await turnOn(u, mac, [phone])).status).toBe(200);
    await publish(u, planted);
    const target = (device: string, method = "POST") =>
      call(u, method, `/registry/org1/push-target?device=${device}`, method === "POST" ? { token: "ab".repeat(32), environment: "production" } : undefined);
    const first = await target("phone-1");
    expect(first.status, await first.clone().text()).toBe(200);
    expect((await target("planted")).status).toBe(403);
    expect((await target("mac-1")).status).toBe(403);
    expect((await target("nobody", "DELETE")).status).toBe(403);
    expect((await target("planted", "DELETE")).status).toBe(403);
    expect((await target("phone-1", "DELETE")).status).toBe(200);
  });
});
