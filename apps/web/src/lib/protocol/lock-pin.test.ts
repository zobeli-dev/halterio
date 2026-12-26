import { describe, expect, test } from "bun:test";
import { b64url } from "./device-key";
import { approvalMessage, lockMessage, type ChainEntry, type LockRecord } from "./account-lock";
import { EMPTY_PIN, applyPin, confirmPin, parsePin } from "./lock-pin";

async function dev(deviceId: string) {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
  const sign = async (m: string) => b64url(new Uint8Array(await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, new TextEncoder().encode(m))));
  const entry: ChainEntry = {
    deviceId,
    kind: "computer",
    publicKey: b64url(crypto.getRandomValues(new Uint8Array(32))),
    signingKey: b64url(new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey))),
    revoked: false,
  };
  return { entry, sign };
}

async function turnedOn(d: Awaited<ReturnType<typeof dev>>, seq = 1, generation = 1, enabled = true): Promise<{ record: LockRecord; entry: ChainEntry }> {
  const entry = { ...d.entry, approvedBy: { deviceId: d.entry.deviceId, generation, sig: await d.sign(approvalMessage("u1", generation, d.entry.deviceId, d.entry)) } };
  const unsigned = { enabled, generation, seq, rootDeviceId: d.entry.deviceId, by: d.entry.deviceId };
  return { record: { ...unsigned, sig: await d.sign(lockMessage("u1", unsigned)) }, entry };
}

describe("the browser's account lock pin (F3-4)", () => {
  test("takes the first read's record, then only locks from devices it saw while off", async () => {
    const mac = await dev("mac");
    const intruder = await dev("intruder");
    // First read, lock off: vouches for the mac.
    let { pin } = await applyPin(EMPTY_PIN, "u1", undefined, [mac.entry]);
    expect(pin.seeded).toBe(true);
    expect(Object.keys(pin.vouched)).toEqual(["mac"]);
    // The intruder turns it on: held back.
    const takeover = await turnedOn(intruder);
    const held = await applyPin(pin, "u1", takeover.record, [mac.entry, takeover.entry]);
    expect(held.refused).toBe("unconfirmed");
    expect(held.pin.record).toBeUndefined();
    // Accepted here: taken.
    pin = confirmPin(held.pin, takeover.record);
    const taken = await applyPin(pin, "u1", takeover.record, [mac.entry, takeover.entry]);
    expect(taken.refused).toBeUndefined();
    expect(taken.pin.record).toEqual(takeover.record);
    expect(Object.keys(taken.pin.trusted)).toEqual(["intruder"]);
    // The mac turns it on: taken without asking.
    const fresh = (await applyPin(EMPTY_PIN, "u1", undefined, [mac.entry])).pin;
    const on = await turnedOn(mac);
    expect((await applyPin(fresh, "u1", on.record, [on.entry])).refused).toBeUndefined();
    // A first read with the lock on takes it.
    expect((await applyPin(EMPTY_PIN, "u1", takeover.record, [mac.entry, takeover.entry])).pin.record).toEqual(takeover.record);
  });

  test("ignores an off record while not on, and survives JSON", async () => {
    const mac = await dev("mac");
    const pin = (await applyPin(EMPTY_PIN, "u1", undefined, [mac.entry])).pin;
    const off = (await turnedOn(mac, 2 ** 40 - 1, 2 ** 40 - 1, false)).record;
    const after = await applyPin(pin, "u1", off, [mac.entry]);
    expect(after.refused).toBeUndefined();
    expect(after.pin.record).toBeUndefined();
    expect(parsePin(JSON.stringify(after.pin))).toEqual(after.pin);
    expect(parsePin("not json")).toEqual(EMPTY_PIN);
  });
});
