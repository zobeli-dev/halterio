// This browser as a device of the account (docs/design/one-connection-model.md §3, §7):
// an X25519 key for Direct Link's Noise and an Ed25519 key for signing, made with
// WebCrypto as non-extractable keys at the first sign-in and kept in IndexedDB as
// CryptoKey objects. Page script can use them while the page is open (every DH is a
// `deriveBits`, every signature a `sign`), but never read them out: an XSS can't take
// the key away, and revoking the browser ends it.
//
// Its id in the account directory is `browser-` and its Noise key's fingerprint
// (identity.rs `fingerprint`, without the dashes), so it needs no storage of its own and
// changes only with the key.
//
// Safari (26.6 at least) accepts an X25519 CryptoKey in IndexedDB and silently keeps
// nothing: the record that holds one is gone, even when read back at once. Ed25519 and
// AES keys survive. There the Noise key is kept wrapped instead (`v: 2`): its PKCS#8
// bytes AES-GCM-encrypted under a non-extractable AES key stored beside them, and
// unwrapped into a non-extractable X25519 key at each load. Page script can still
// unwrap it on purpose, so on such a browser an XSS could copy the Noise key; it ends,
// like every key here, when the browser is revoked. Browsers that keep X25519 keys
// (Chrome, Edge, Firefox) stay on `v: 1`. Each load tries whether the browser keeps the
// key by now, and moves to `v: 1` for good once it does (WB-3).
//
// The keys belong to the user who made them (WB-4): the record carries that user's id, and
// another user signing in to the same browser profile gets new keys, never the old ones.
// A record from before this (no user id) is "unclaimed": it stays unclaimed until the
// signed-in user's directory lists its device (BrowserDevice then calls `claim`), and
// BrowserDevice drops it when that directory doesn't list it. A failed directory read
// leaves it unclaimed, so it is checked again at the next load (review F1-15).
//
// A browser without WebCrypto X25519 or Ed25519 gets `InsecureBrowserError`: the app
// tells the person "This browser can’t connect securely" and never falls back to
// plaintext for a computer that speaks Direct Link.

import { blake2s } from "@noble/hashes/blake2.js";
import { webCryptoDhKey, type DhKey, type EphemeralSource } from "./noise";

export const DEVICE_KIND = "browser";
/** What the directory and hosts show for the platform. */
export const DEVICE_PLATFORM = "web";

/** This browser's keys, usable but never readable. */
export interface DeviceKeys {
  /** `browser-{16 hex}`. */
  readonly deviceId: string;
  /** The Noise static key. */
  readonly noise: DhKey;
  /** Raw Ed25519 public key. */
  readonly signingPublic: Uint8Array;
  sign(message: Uint8Array): Promise<Uint8Array>;
  /** Handshake ephemerals; default fresh WebCrypto keys (tests use their own). */
  readonly ephemeral?: EphemeralSource;
  /** Kept from before keys were tied to a user (WB-4): only the user's directory can say
   * whether they are this user's. */
  readonly unclaimed?: boolean;
}

/** Where this browser's keys come from. */
export interface DeviceKeyProvider {
  /** `userId`'s keys, made and saved the first time. Keys another user made here are
   * deleted, never returned (WB-4). Rejects with `InsecureBrowserError` when the browser can't. */
  load(userId: string): Promise<DeviceKeys>;
  /** Delete the keys (sign-out). The next `load` makes new ones, with a new device id. */
  forget(): Promise<void>;
  /** Mark unclaimed keys as `userId`'s, once that user's directory listed them (WB-4). */
  claim?(userId: string): Promise<void>;
}

export class InsecureBrowserError extends Error {
  constructor(detail: string) {
    super(`insecure_browser: ${detail}`);
    this.name = "InsecureBrowserError";
  }
}

const encoder = new TextEncoder();

export function b64url(bytes: Uint8Array): string {
  let text = "";
  for (const b of bytes) text += String.fromCharCode(b);
  return btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function fromB64url(text: string): Uint8Array | undefined {
  try {
    const raw = atob(text.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (text.length % 4)) % 4));
    return Uint8Array.from(raw, (c) => c.charCodeAt(0));
  } catch {
    return undefined;
  }
}

/** identity.rs `fingerprint`: BLAKE2s over a fixed domain and the key, first 8 bytes in hex, dashed in fours. */
export function fingerprint(publicKey: Uint8Array): string {
  const digest = blake2s(new Uint8Array([...encoder.encode("halterio-fingerprint-v1\0"), ...publicKey]));
  const hex = [...digest.subarray(0, 8)].map((b) => b.toString(16).padStart(2, "0")).join("");
  return hex.match(/.{4}/g)!.join("-");
}

export const deviceIdFor = (noisePublic: Uint8Array): string => `browser-${fingerprint(noisePublic).replace(/-/g, "")}`;

/**
 * The message a directory `proof` signs (signing.rs `directory_proof_message`, the edge's
 * `proofMessage`): a fixed domain and one field per line. The three must stay byte for
 * byte the same; crates/remote/tests/vectors/directory-proof.json pins it.
 */
export function proofMessage(userId: string, d: { deviceId: string; kind: string; publicKey: string; signingKey: string }): string {
  return ["halterio-account-device-v1", userId, d.deviceId, d.kind, d.publicKey, d.signingKey].join("\n");
}

/** The entry this browser publishes for `userId`, with its proof. */
export async function publishBody(keys: DeviceKeys, userId: string, name: string): Promise<Record<string, unknown>> {
  const publicKey = b64url(keys.noise.publicKey);
  const signingKey = b64url(keys.signingPublic);
  const proof = await keys.sign(encoder.encode(proofMessage(userId, { deviceId: keys.deviceId, kind: DEVICE_KIND, publicKey, signingKey })));
  return { deviceId: keys.deviceId, kind: DEVICE_KIND, name, platform: DEVICE_PLATFORM, publicKey, signingKey, addresses: [], proof: b64url(proof) };
}

/** "Chrome on macOS", from the user agent. */
export function browserName(userAgent: string, uaPlatform?: string): string {
  const ua = userAgent;
  const browser = /Edg\//.test(ua)
    ? "Edge"
    : /OPR\//.test(ua)
      ? "Opera"
      : /Firefox\//.test(ua)
        ? "Firefox"
        : /Chrome\//.test(ua) || /CriOS\//.test(ua)
          ? "Chrome"
          : /Safari\//.test(ua)
            ? "Safari"
            : "Browser";
  const p = uaPlatform ?? "";
  const os = /iPhone|iPad|iPod/.test(ua)
    ? "iOS"
    : /Android/.test(ua) || p === "Android"
      ? "Android"
      : /Mac OS X|Macintosh/.test(ua) || p === "macOS"
        ? "macOS"
        : /Windows/.test(ua) || p === "Windows"
          ? "Windows"
          : /CrOS/.test(ua) || p === "Chrome OS"
            ? "ChromeOS"
            : /Linux/.test(ua) || p === "Linux"
              ? "Linux"
              : "";
  return os ? `${browser} on ${os}` : browser;
}

/** This browser's name, as the directory lists it. */
export function thisBrowserName(): string {
  const n = (globalThis as { navigator?: { userAgent?: string; userAgentData?: { platform?: string } } }).navigator;
  return browserName(n?.userAgent ?? "", n?.userAgentData?.platform);
}

// ───────────────────────────── WebCrypto + IndexedDB ─────────────────────────────

const DB_NAME = "halterio-device";
const STORE = "keys";
const RECORD = "device";
/** Where a plain key is tried before it replaces a wrapped one. */
const TRIAL = "device-trial";

interface StoredKeys {
  v: 1;
  deviceId: string;
  /** Who made them (WB-4); missing on records from before. */
  userId?: string;
  noisePrivate: CryptoKey;
  noisePublic: Uint8Array;
  signingPrivate: CryptoKey;
  signingPublic: Uint8Array;
  createdAt: number;
}

/** For a browser that can't keep an X25519 CryptoKey: the Noise key wrapped under an AES key it can keep. */
interface WrappedKeys {
  v: 2;
  deviceId: string;
  userId?: string;
  /** AES-GCM, non-extractable, `unwrapKey` only. */
  wrapKey: CryptoKey;
  /** The Noise private key as PKCS#8, AES-GCM-encrypted under `wrapKey`. */
  noiseWrapped: Uint8Array;
  noiseIv: Uint8Array;
  noisePublic: Uint8Array;
  signingPrivate: CryptoKey;
  signingPublic: Uint8Array;
  createdAt: number;
}

type Stored = StoredKeys | WrappedKeys;

function request<T>(req: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error("IndexedDB request failed"));
  });
}

/** A transaction's end: resolves once committed, rejects when aborted. */
function done(tx: IDBTransaction): Promise<void> {
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(tx.error ?? new Error("IndexedDB transaction aborted"));
    tx.onerror = () => reject(tx.error ?? new Error("IndexedDB transaction failed"));
  });
}

function openDb(idb: IDBFactory): Promise<IDBDatabase> {
  const req = idb.open(DB_NAME, 1);
  req.onupgradeneeded = () => {
    if (!req.result.objectStoreNames.contains(STORE)) req.result.createObjectStore(STORE);
  };
  return request(req);
}

const describeError = (error: unknown): string => (error instanceof Error ? error.message : String(error));

/** Check an X25519 private key does a DH here. */
async function checkDh(subtle: SubtleCrypto, privateKey: CryptoKey): Promise<void> {
  const peer = (await subtle.generateKey({ name: "X25519" }, false, ["deriveBits"])) as CryptoKeyPair;
  await subtle.deriveBits({ name: "X25519", public: peer.publicKey }, privateKey, 256);
}

/** A fresh Ed25519 key, non-extractable, checked with a signature. */
async function generateSigning(subtle: SubtleCrypto): Promise<CryptoKeyPair> {
  try {
    const signing = (await subtle.generateKey({ name: "Ed25519" }, false, ["sign", "verify"])) as CryptoKeyPair;
    await subtle.sign({ name: "Ed25519" }, signing.privateKey, new Uint8Array(1));
    if (signing.privateKey.extractable) throw new Error("the key is extractable");
    return signing;
  } catch (error) {
    throw new InsecureBrowserError(`Ed25519: ${describeError(error)}`);
  }
}

const subtleOrThrow = (): SubtleCrypto => {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) throw new InsecureBrowserError("no WebCrypto");
  return subtle;
};

/** Make fresh non-extractable keys and check they work here (a DH and a signature). */
async function generate(): Promise<StoredKeys> {
  const subtle = subtleOrThrow();
  let noise: CryptoKeyPair;
  try {
    noise = (await subtle.generateKey({ name: "X25519" }, false, ["deriveBits"])) as CryptoKeyPair;
    await checkDh(subtle, noise.privateKey);
  } catch (error) {
    throw new InsecureBrowserError(`X25519: ${describeError(error)}`);
  }
  const signing = await generateSigning(subtle);
  if (noise.privateKey.extractable) throw new InsecureBrowserError("keys are extractable");
  const noisePublic = new Uint8Array(await subtle.exportKey("raw", noise.publicKey));
  const signingPublic = new Uint8Array(await subtle.exportKey("raw", signing.publicKey));
  return { v: 1, deviceId: deviceIdFor(noisePublic), noisePrivate: noise.privateKey, noisePublic, signingPrivate: signing.privateKey, signingPublic, createdAt: Date.now() };
}

/** Fresh keys for a browser that can't keep an X25519 CryptoKey: the Noise key wrapped (see the top). */
async function generateWrapped(): Promise<WrappedKeys> {
  const subtle = subtleOrThrow();
  try {
    // Extractable only long enough to wrap it; this object is dropped below.
    const noise = (await subtle.generateKey({ name: "X25519" }, true, ["deriveBits"])) as CryptoKeyPair;
    const wrapKey = await subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["wrapKey", "unwrapKey"]);
    const noiseIv = crypto.getRandomValues(new Uint8Array(12));
    const noiseWrapped = new Uint8Array(await subtle.wrapKey("pkcs8", noise.privateKey, wrapKey, { name: "AES-GCM", iv: noiseIv }));
    const noisePublic = new Uint8Array(await subtle.exportKey("raw", noise.publicKey));
    const signing = await generateSigning(subtle);
    const signingPublic = new Uint8Array(await subtle.exportKey("raw", signing.publicKey));
    if (wrapKey.extractable) throw new Error("the wrapping key is extractable");
    return { v: 2, deviceId: deviceIdFor(noisePublic), wrapKey, noiseWrapped, noiseIv, noisePublic, signingPrivate: signing.privateKey, signingPublic, createdAt: Date.now() };
  } catch (error) {
    if (error instanceof InsecureBrowserError) throw error;
    throw new InsecureBrowserError(`X25519 (wrapped): ${describeError(error)}`);
  }
}

/** The Noise private key of a stored record, as a non-extractable CryptoKey. */
async function noisePrivateOf(stored: Stored): Promise<CryptoKey> {
  if (stored.v === 1) return stored.noisePrivate;
  const subtle = subtleOrThrow();
  try {
    const key = await subtle.unwrapKey(
      "pkcs8",
      stored.noiseWrapped as Uint8Array<ArrayBuffer>,
      stored.wrapKey,
      { name: "AES-GCM", iv: stored.noiseIv as Uint8Array<ArrayBuffer> },
      { name: "X25519" },
      false,
      ["deriveBits"]
    );
    await checkDh(subtle, key);
    return key;
  } catch (error) {
    throw new InsecureBrowserError(`X25519 (unwrap): ${describeError(error)}`);
  }
}

async function asKeys(stored: Stored, unclaimed = false): Promise<DeviceKeys> {
  const noisePrivate = await noisePrivateOf(stored);
  return {
    ...(unclaimed ? { unclaimed: true } : {}),
    deviceId: stored.deviceId,
    noise: webCryptoDhKey(noisePrivate, stored.noisePublic),
    signingPublic: stored.signingPublic,
    sign: async (message) => new Uint8Array(await crypto.subtle.sign({ name: "Ed25519" }, stored.signingPrivate, message as Uint8Array<ArrayBuffer>)),
  };
}

/** A wrapped record with its Noise key as the CryptoKey itself, for a browser that keeps one. */
async function unwrapped(stored: WrappedKeys): Promise<StoredKeys> {
  const { v: _, wrapKey: _key, noiseWrapped: _wrapped, noiseIv: _iv, ...same } = stored;
  return { ...same, v: 1, noisePrivate: await noisePrivateOf(stored) };
}

/** Whose a stored record is, for `userId` signing in (WB-4). */
export function recordOwner(stored: { userId?: unknown }, userId: string): "mine" | "unclaimed" | "other" {
  if (stored.userId === undefined || stored.userId === null) return "unclaimed";
  return stored.userId === userId ? "mine" : "other";
}

const isStored = (value: unknown): value is Stored => {
  const v = value as Record<string, unknown> | undefined;
  if (!v || typeof v.deviceId !== "string" || (v.userId !== undefined && typeof v.userId !== "string") || !(v.noisePublic instanceof Uint8Array) || !(v.signingPublic instanceof Uint8Array) || typeof v.signingPrivate !== "object") return false;
  if (v.v === 1) return typeof v.noisePrivate === "object";
  if (v.v === 2) return typeof v.wrapKey === "object" && v.noiseWrapped instanceof Uint8Array && v.noiseIv instanceof Uint8Array;
  return false;
};

/**
 * The browser's own keys, in IndexedDB. Two tabs signing in at once agree on one set:
 * each makes keys, then keeps whatever a single readwrite transaction finds first.
 */
export function browserDeviceKeys(idb: IDBFactory | undefined = (globalThis as { indexedDB?: IDBFactory }).indexedDB): DeviceKeyProvider {
  let loaded: { userId: string; keys: Promise<DeviceKeys> } | undefined;
  const load = async (userId: string): Promise<DeviceKeys> => {
    if (!idb) throw new InsecureBrowserError("no IndexedDB");
    const db = await openDb(idb);
    const read = async (): Promise<unknown> => request(db.transaction(STORE, "readonly").objectStore(STORE).get(RECORD));
    /** Save `fresh` unless another tab saved keys first; what's there afterwards, if anything. */
    const save = async (fresh: Stored): Promise<unknown> => {
      const tx = db.transaction(STORE, "readwrite");
      const committed = done(tx);
      const store = tx.objectStore(STORE);
      const raced = await request(store.get(RECORD));
      if (!isStored(raced)) store.put(fresh, RECORD);
      try {
        await committed;
      } catch (error) {
        throw new InsecureBrowserError(`IndexedDB can’t keep the keys: ${describeError(error)}`);
      }
      return read();
    };
    const remove = async (): Promise<void> => {
      const tx = db.transaction(STORE, "readwrite");
      const committed = done(tx);
      tx.objectStore(STORE).delete(RECORD);
      tx.objectStore(STORE).delete(TRIAL);
      await committed;
    };
    /** `stored` as `v: 1` where the browser keeps X25519 keys now; as it is otherwise. Tried
     * beside the record: one that doesn't survive must not take the only copy with it. */
    const upgrade = async (stored: Stored): Promise<Stored> => {
      if (stored.v === 1) return stored;
      try {
        const plain = await unwrapped(stored);
        const trial = db.transaction(STORE, "readwrite");
        const written = done(trial);
        trial.objectStore(STORE).put(plain, TRIAL);
        await written;
        const tx = db.transaction(STORE, "readwrite");
        const committed = done(tx);
        const store = tx.objectStore(STORE);
        const kept = await request(store.get(TRIAL));
        // Another tab may have changed the record meanwhile (a claim, a sign-out).
        const current = await request(store.get(RECORD));
        const same = isStored(current) && current.v === 2 && current.deviceId === stored.deviceId;
        const moved = isStored(kept) && kept.v === 1 && kept.deviceId === stored.deviceId && same;
        if (moved) store.put(current.userId === undefined ? kept : { ...kept, userId: current.userId }, RECORD);
        store.delete(TRIAL);
        await committed;
        return moved ? plain : stored;
      } catch {
        return stored;
      }
    };
    try {
      let existing = await read();
      if (isStored(existing)) existing = await upgrade(existing);
      if (isStored(existing)) {
        const owner = recordOwner(existing, userId);
        if (owner === "mine") return await asKeys(existing);
        // Not marked as this user's yet: BrowserDevice claims it once their directory
        // lists it, and drops it if it doesn't.
        if (owner === "unclaimed") return await asKeys(existing, true);
        // Another user's keys: never theirs to use. New ones below.
        await remove();
      }
      // Some engines accept a CryptoKey and keep nothing (Safari for X25519 keys). A key
      // that doesn't survive would mint a new device on every load, so read it back, and
      // keep the Noise key wrapped when the plain one is gone.
      const kept = await save({ ...(await generate()), userId });
      if (isStored(kept) && recordOwner(kept, userId) === "mine") return await asKeys(kept);
      const wrapped = await save({ ...(await generateWrapped()), userId });
      if (isStored(wrapped) && recordOwner(wrapped, userId) === "mine") return await asKeys(wrapped);
      throw new InsecureBrowserError("IndexedDB doesn’t keep WebCrypto keys in this browser");
    } finally {
      db.close();
    }
  };
  return {
    load(userId) {
      if (loaded?.userId !== userId) {
        const keys = load(userId).catch((error: unknown) => {
          if (loaded?.keys === keys) loaded = undefined;
          throw error;
        });
        loaded = { userId, keys };
      }
      return loaded.keys;
    },
    async claim(userId) {
      if (!idb) return;
      const db = await openDb(idb);
      try {
        const tx = db.transaction(STORE, "readwrite");
        const committed = done(tx);
        const store = tx.objectStore(STORE);
        const existing = await request(store.get(RECORD));
        if (isStored(existing) && recordOwner(existing, userId) === "unclaimed") store.put({ ...existing, userId }, RECORD);
        await committed;
      } finally {
        db.close();
      }
      if (loaded?.userId === userId) {
        const keys = loaded.keys.then(({ unclaimed: _, ...keys }) => keys);
        loaded = { userId, keys };
      }
    },
    async forget() {
      loaded = undefined;
      if (!idb) return;
      const db = await openDb(idb);
      try {
        const store = db.transaction(STORE, "readwrite").objectStore(STORE);
        store.delete(TRIAL);
        await request(store.delete(RECORD));
      } finally {
        db.close();
      }
    },
  };
}
