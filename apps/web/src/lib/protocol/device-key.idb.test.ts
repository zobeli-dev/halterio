import { describe, expect, test } from "bun:test";
import { browserDeviceKeys, InsecureBrowserError } from "./device-key";

// A small in-memory IndexedDB: just what `browserDeviceKeys` uses. `drops` says which
// values it accepts and keeps nothing of, as Safari does with X25519 CryptoKeys.
type Drops = (value: unknown) => boolean;

const holdsX25519 = (value: unknown): boolean => {
  if (value instanceof CryptoKey) return value.algorithm.name === "X25519";
  if (value && typeof value === "object" && !(value instanceof Uint8Array)) return Object.values(value).some(holdsX25519);
  return false;
};

function fakeIdb(drops: Drops = () => false): { idb: IDBFactory; records: Map<string, unknown> } {
  const records = new Map<string, unknown>();
  const later = (fn: () => void) => setTimeout(fn, 0);
  const makeRequest = <T>(run: () => T, tx?: { pending: number; settle(): void }) => {
    const req: { result?: T; error?: unknown; onsuccess?: () => void; onerror?: () => void } = {};
    if (tx) tx.pending++;
    later(() => {
      req.result = run();
      req.onsuccess?.();
      if (tx) {
        tx.pending--;
        tx.settle();
      }
    });
    return req;
  };
  const db = {
    objectStoreNames: { contains: (_: string) => true },
    createObjectStore: () => undefined,
    close: () => undefined,
    transaction(_store: string, _mode?: string) {
      const tx = {
        pending: 0,
        oncomplete: undefined as undefined | (() => void),
        onerror: undefined as undefined | (() => void),
        onabort: undefined as undefined | (() => void),
        settle() {
          later(() => {
            if (tx.pending === 0) tx.oncomplete?.();
          });
        },
        objectStore: () => ({
          get: (key: string) => makeRequest(() => (records.has(key) ? structuredClone(records.get(key)) : undefined), tx),
          put: (value: unknown, key: string) =>
            makeRequest(() => {
              if (!drops(value)) records.set(key, structuredClone(value));
              return key;
            }, tx),
          delete: (key: string) => makeRequest(() => records.delete(key), tx),
        }),
      };
      return tx;
    },
  };
  const idb = {
    open: () => {
      const req = makeRequest(() => db) as { onupgradeneeded?: () => void };
      return req;
    },
  } as unknown as IDBFactory;
  return { idb, records };
}

/** Check the keys do a DH and verify their signature. */
async function works(keys: Awaited<ReturnType<ReturnType<typeof browserDeviceKeys>["load"]>>): Promise<void> {
  const peer = (await crypto.subtle.generateKey({ name: "X25519" }, false, ["deriveBits"])) as CryptoKeyPair;
  const peerPublic = new Uint8Array(await crypto.subtle.exportKey("raw", peer.publicKey));
  const mine = await keys.noise.dh(peerPublic);
  const theirs = new Uint8Array(await crypto.subtle.deriveBits({ name: "X25519", public: await crypto.subtle.importKey("raw", keys.noise.publicKey as Uint8Array<ArrayBuffer>, { name: "X25519" }, true, []) }, peer.privateKey, 256));
  expect(mine).toEqual(theirs);
  const message = new TextEncoder().encode("hello");
  const signature = await keys.sign(message);
  const verifier = await crypto.subtle.importKey("raw", keys.signingPublic as Uint8Array<ArrayBuffer>, { name: "Ed25519" }, true, ["verify"]);
  expect(await crypto.subtle.verify({ name: "Ed25519" }, verifier, signature as Uint8Array<ArrayBuffer>, message)).toBe(true);
}

// Bun (1.2) makes X25519 keys but can't `deriveBits` with them, and `load` checks a DH,
// so these run only where the runtime can. In browsers: `bun scripts/device-key-check.ts`.
const dhWorks = await (async () => {
  try {
    const k = (await crypto.subtle.generateKey({ name: "X25519" }, false, ["deriveBits"])) as CryptoKeyPair;
    await crypto.subtle.deriveBits({ name: "X25519", public: k.publicKey }, k.privateKey, 256);
    return true;
  } catch {
    return false;
  }
})();

describe.skipIf(!dhWorks)("browserDeviceKeys", () => {
  test("keeps plain CryptoKeys where the browser can (v1), and the same device after a reload", async () => {
    const { idb, records } = fakeIdb();
    const first = await browserDeviceKeys(idb).load("user_a");
    expect((records.get("device") as { v: number }).v).toBe(1);
    await works(first);
    const again = await browserDeviceKeys(idb).load("user_a");
    expect(again.deviceId).toBe(first.deviceId);
    await works(again);
  });

  test("keeps the Noise key wrapped where X25519 CryptoKeys are dropped (Safari), and the same device after a reload", async () => {
    const { idb, records } = fakeIdb(holdsX25519);
    const first = await browserDeviceKeys(idb).load("user_a");
    const stored = records.get("device") as { v: number; wrapKey: CryptoKey };
    expect(stored.v).toBe(2);
    expect(stored.wrapKey.extractable).toBe(false);
    expect(holdsX25519(stored)).toBe(false);
    await works(first);
    const again = await browserDeviceKeys(idb).load("user_a");
    expect(again.deviceId).toBe(first.deviceId);
    expect(again.noise.publicKey).toEqual(first.noise.publicKey);
    await works(again);
  });

  test("a wrapped key moves to a plain CryptoKey once the browser keeps those (WB-3)", async () => {
    let keepsX25519 = false;
    const { idb, records } = fakeIdb((value) => !keepsX25519 && holdsX25519(value));
    const first = await browserDeviceKeys(idb).load("user_a");
    await browserDeviceKeys(idb).load("user_a");
    expect((records.get("device") as { v: number }).v).toBe(2);
    expect([...records.keys()]).toEqual(["device"]);
    keepsX25519 = true;
    const moved = await browserDeviceKeys(idb).load("user_a");
    expect(moved.deviceId).toBe(first.deviceId);
    const stored = records.get("device") as Record<string, unknown> & { noisePrivate: CryptoKey };
    expect(stored.v).toBe(1);
    expect(stored.userId).toBe("user_a");
    expect(stored.noisePrivate.extractable).toBe(false);
    // Nothing left to unwrap.
    expect("wrapKey" in stored || "noiseWrapped" in stored).toBe(false);
    expect([...records.keys()]).toEqual(["device"]);
    await works(moved);
    await works(await browserDeviceKeys(idb).load("user_a"));
  });

  test("refuses when nothing is kept", async () => {
    const { idb } = fakeIdb(() => true);
    expect(browserDeviceKeys(idb).load("user_a")).rejects.toBeInstanceOf(InsecureBrowserError);
  });

  test("another user signing in here gets new keys, and the old ones are gone (WB-4)", async () => {
    const { idb, records } = fakeIdb();
    const first = await browserDeviceKeys(idb).load("user_a");
    expect((records.get("device") as { userId: string }).userId).toBe("user_a");
    const other = await browserDeviceKeys(idb).load("user_b");
    expect(other.deviceId).not.toBe(first.deviceId);
    expect((records.get("device") as { userId: string }).userId).toBe("user_b");
    expect((await browserDeviceKeys(idb).load("user_b")).deviceId).toBe(other.deviceId);
  });

  test("a record from before keys were tied to a user is taken as unclaimed (WB-4)", async () => {
    const { idb, records } = fakeIdb();
    const first = await browserDeviceKeys(idb).load("user_a");
    const { userId: _, ...legacy } = records.get("device") as Record<string, unknown>;
    records.set("device", legacy);
    const again = await browserDeviceKeys(idb).load("user_a");
    expect(again.deviceId).toBe(first.deviceId);
    expect(again.unclaimed).toBe(true);
    // F1-15: not stamped with the user until their directory lists it.
    expect((records.get("device") as { userId?: string }).userId).toBeUndefined();
    const provider = browserDeviceKeys(idb);
    await provider.load("user_a");
    await provider.claim!("user_a");
    expect((records.get("device") as { userId: string }).userId).toBe("user_a");
    expect((await provider.load("user_a")).unclaimed).toBeUndefined();
  });

  test("forget makes a new device", async () => {
    const { idb } = fakeIdb(holdsX25519);
    const provider = browserDeviceKeys(idb);
    const first = await provider.load("user_a");
    await provider.forget();
    const second = await provider.load("user_a");
    expect(second.deviceId).not.toBe(first.deviceId);
  });
});
