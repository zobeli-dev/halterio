// Direct Link's resume in the browser: the `IK` initiator of
// `Noise_IK_25519_ChaChaPoly_BLAKE2s` and the transport session after it, as
// crates/remote/src/noise.rs and frame.rs run them (docs/design/one-connection-model.md §7).
//
// - **DH goes through a `DhKey`.** The browser's static key is a non-extractable
//   WebCrypto X25519 key (device-key.ts), so every DH with it is a `deriveBits` call;
//   the ephemeral is a fresh WebCrypto key too. Tests pass keys made from fixed scalars.
// - **ChaChaPoly and BLAKE2s are @noble/ciphers and @noble/hashes** (pure JS, audited,
//   no WASM or eval, so the app's CSP is unchanged). WebCrypto has neither.
// - **Transport framing is Direct Link's**: every plaintext starts with a fragment
//   header (MORE 0, LAST 1); an envelope is at most 16 MiB; each direction rekeys
//   (Noise's REKEY) after 1 GiB of ciphertext, counted as the Rust side counts it.
//
// crates/remote/tests/vectors/noise-ik.json is a transcript the Rust side writes;
// noise.test.ts replays it.

import { chacha20poly1305 } from "@noble/ciphers/chacha.js";
import { blake2s } from "@noble/hashes/blake2.js";
import { hmac } from "@noble/hashes/hmac.js";

export const RESUME_PATTERN = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
/** The resume prelude (frame.rs `Prelude::resume().encode()`): the first message, and the prologue. */
export const RESUME_PRELUDE = '{"v":1,"mode":"resume"}';
export const KEY_LEN = 32;
export const TAG_LEN = 16;
export const MAX_NOISE_MESSAGE = 65_535;
/** Envelope bytes per transport message: one Noise message minus the tag and the header. */
export const MAX_FRAGMENT = MAX_NOISE_MESSAGE - TAG_LEN - 1;
export const MAX_ENVELOPE = 16 * 1024 * 1024;
export const REKEY_AFTER_BYTES = 2 ** 30;
const MORE = 0;
const LAST = 1;

/** Control envelopes (link.rs `Control`). RPC frames always carry `id`, so never parse as one. */
export const CONTROL_ECHO = '{"remote":"echo"}';
export const CONTROL_REVOKED = '{"remote":"revoked"}';

export class NoiseError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "NoiseError";
  }
}

/** An X25519 key that can do DH without showing its private half. */
export interface DhKey {
  /** Raw 32-byte public key. */
  readonly publicKey: Uint8Array;
  dh(peerPublic: Uint8Array): Promise<Uint8Array>;
}

/** Makes the handshake's ephemeral key. */
export type EphemeralSource = () => Promise<DhKey>;

/** A WebCrypto X25519 private key as a `DhKey`: every DH is a `deriveBits`. */
export function webCryptoDhKey(privateKey: CryptoKey, publicKey: Uint8Array): DhKey {
  return {
    publicKey,
    async dh(peer) {
      const remote = await crypto.subtle.importKey("raw", copy(peer), { name: "X25519" }, false, []);
      return new Uint8Array(await crypto.subtle.deriveBits({ name: "X25519", public: remote }, privateKey, 256));
    },
  };
}

/** A fresh non-extractable WebCrypto ephemeral for each handshake. */
export const webCryptoEphemeral: EphemeralSource = async () => {
  const pair = (await crypto.subtle.generateKey({ name: "X25519" }, false, ["deriveBits"])) as CryptoKeyPair;
  const publicKey = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
  return webCryptoDhKey(pair.privateKey, publicKey);
};

const EMPTY = new Uint8Array(0);

function copy(bytes: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(bytes.length);
  out.set(bytes);
  return out;
}

function concat(...parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

const hash = (data: Uint8Array): Uint8Array => blake2s(data);
const mac = (key: Uint8Array, data: Uint8Array): Uint8Array => hmac(blake2s, key, data);

/** Noise's HKDF with HMAC-BLAKE2s, two outputs. */
function hkdf2(chainingKey: Uint8Array, ikm: Uint8Array): [Uint8Array, Uint8Array] {
  const temp = mac(chainingKey, ikm);
  const one = mac(temp, Uint8Array.of(1));
  const two = mac(temp, concat(one, Uint8Array.of(2)));
  return [one, two];
}

/** ChaChaPoly's 96-bit nonce: 32 zero bits, then the counter little-endian. */
function nonceBytes(n: number | "max"): Uint8Array {
  const out = new Uint8Array(12);
  if (n === "max") {
    out.fill(0xff, 4);
    return out;
  }
  const view = new DataView(out.buffer);
  view.setUint32(4, n >>> 0, true);
  view.setUint32(8, Math.floor(n / 2 ** 32), true);
  return out;
}

class CipherState {
  private key: Uint8Array | undefined;
  private n = 0;

  get hasKey(): boolean {
    return this.key !== undefined;
  }

  initialize(key: Uint8Array): void {
    this.key = key;
    this.n = 0;
  }

  encrypt(ad: Uint8Array, plaintext: Uint8Array): Uint8Array {
    if (!this.key) return plaintext;
    if (this.n >= Number.MAX_SAFE_INTEGER) throw new NoiseError("nonce exhausted");
    const out = chacha20poly1305(this.key, nonceBytes(this.n), ad).encrypt(plaintext);
    this.n++;
    return out;
  }

  decrypt(ad: Uint8Array, ciphertext: Uint8Array): Uint8Array {
    if (!this.key) return ciphertext;
    if (this.n >= Number.MAX_SAFE_INTEGER) throw new NoiseError("nonce exhausted");
    let out: Uint8Array;
    try {
      out = chacha20poly1305(this.key, nonceBytes(this.n), ad).decrypt(ciphertext);
    } catch {
      throw new NoiseError("decrypt error");
    }
    this.n++;
    return out;
  }

  /** Noise's REKEY: the first 32 bytes of encrypting 32 zeros at nonce 2^64-1. The counter stays. */
  rekey(): void {
    if (!this.key) return;
    this.key = chacha20poly1305(this.key, nonceBytes("max"), EMPTY).encrypt(new Uint8Array(32)).subarray(0, 32);
  }
}

class SymmetricState {
  private ck: Uint8Array;
  h: Uint8Array;
  readonly cipher = new CipherState();

  constructor(protocolName: string) {
    const name = new TextEncoder().encode(protocolName);
    this.h = name.length <= 32 ? concat(name, new Uint8Array(32 - name.length)) : hash(name);
    this.ck = this.h;
  }

  mixHash(data: Uint8Array): void {
    this.h = hash(concat(this.h, data));
  }

  mixKey(ikm: Uint8Array): void {
    const [ck, key] = hkdf2(this.ck, ikm);
    this.ck = ck;
    this.cipher.initialize(key);
  }

  encryptAndHash(plaintext: Uint8Array): Uint8Array {
    const out = this.cipher.encrypt(this.h, plaintext);
    this.mixHash(out);
    return out;
  }

  decryptAndHash(ciphertext: Uint8Array): Uint8Array {
    const out = this.cipher.decrypt(this.h, ciphertext);
    this.mixHash(ciphertext);
    return out;
  }

  split(): [Uint8Array, Uint8Array] {
    return hkdf2(this.ck, EMPTY);
  }
}

export interface IkInitiatorOptions {
  /** This device's static key. */
  s: DhKey;
  /** The host's static key, from the account directory: the handshake fails unless the host holds it. */
  rs: Uint8Array;
  /** The prelude's exact bytes. */
  prologue: Uint8Array;
  /** Default: a fresh WebCrypto key. */
  ephemeral?: EphemeralSource;
  /** Tests only: rekey sooner than 1 GiB. */
  rekeyAfterBytes?: number;
}

/**
 * The client side of a resume: `-> e, es, s, ss` then `<- e, ee, se`. Write message one,
 * read message two, then take the session.
 */
export class IkInitiator {
  private readonly state = new SymmetricState(RESUME_PATTERN);
  private e: DhKey | undefined;
  private step: "one" | "two" | "done" = "one";

  constructor(private readonly options: IkInitiatorOptions) {
    if (options.rs.length !== KEY_LEN || options.s.publicKey.length !== KEY_LEN) throw new NoiseError("keys are 32 bytes");
    this.state.mixHash(options.prologue);
    this.state.mixHash(options.rs);
  }

  /** The handshake hash, once finished (both ends agree on it). */
  get handshakeHash(): Uint8Array {
    return this.state.h;
  }

  async writeMessageOne(payload: Uint8Array = EMPTY): Promise<Uint8Array> {
    if (this.step !== "one") throw new NoiseError("message one was written");
    this.step = "two";
    const { s, rs } = this.options;
    const e = await (this.options.ephemeral ?? webCryptoEphemeral)();
    this.e = e;
    this.state.mixHash(e.publicKey);
    this.state.mixKey(await e.dh(rs));
    const encryptedStatic = this.state.encryptAndHash(s.publicKey);
    this.state.mixKey(await s.dh(rs));
    const body = this.state.encryptAndHash(payload);
    const message = concat(e.publicKey, encryptedStatic, body);
    if (message.length > MAX_NOISE_MESSAGE) throw new NoiseError("handshake payload too large");
    return message;
  }

  /** Read the host's answer; returns its payload. A host without the expected key fails here. */
  async readMessageTwo(message: Uint8Array): Promise<Uint8Array> {
    if (this.step !== "two" || !this.e) throw new NoiseError("message two is not expected");
    if (message.length < KEY_LEN + TAG_LEN || message.length > MAX_NOISE_MESSAGE) throw new NoiseError("bad message length");
    this.step = "done";
    const re = message.slice(0, KEY_LEN);
    this.state.mixHash(re);
    this.state.mixKey(await this.e.dh(re));
    this.state.mixKey(await this.options.s.dh(re));
    this.e = undefined;
    return this.state.decryptAndHash(message.subarray(KEY_LEN));
  }

  /** The transport session: the initiator sends with the first key, receives with the second. */
  session(): NoiseSession {
    if (this.step !== "done") throw new NoiseError("the handshake isn't finished");
    const [send, receive] = this.state.split();
    return new NoiseSession(send, receive, this.options.rekeyAfterBytes ?? REKEY_AFTER_BYTES);
  }
}

export interface IkResponderOptions {
  /** The host's static key. */
  s: DhKey;
  prologue: Uint8Array;
  ephemeral?: EphemeralSource;
  rekeyAfterBytes?: number;
}

/**
 * The host side of a resume, for tests: the browser never hosts. It reads message one,
 * says whose key it carried (`remoteStatic`), and writes message two.
 */
export class IkResponder {
  private readonly state = new SymmetricState(RESUME_PATTERN);
  private re: Uint8Array | undefined;
  private rs: Uint8Array | undefined;

  constructor(private readonly options: IkResponderOptions) {
    this.state.mixHash(options.prologue);
    this.state.mixHash(options.s.publicKey);
  }

  get remoteStatic(): Uint8Array | undefined {
    return this.rs;
  }

  get handshakeHash(): Uint8Array {
    return this.state.h;
  }

  async readMessageOne(message: Uint8Array): Promise<Uint8Array> {
    if (message.length < KEY_LEN + KEY_LEN + 2 * TAG_LEN) throw new NoiseError("bad message length");
    const re = message.slice(0, KEY_LEN);
    this.re = re;
    this.state.mixHash(re);
    this.state.mixKey(await this.options.s.dh(re));
    const rs = this.state.decryptAndHash(message.subarray(KEY_LEN, 2 * KEY_LEN + TAG_LEN));
    this.rs = rs;
    this.state.mixKey(await this.options.s.dh(rs));
    return this.state.decryptAndHash(message.subarray(2 * KEY_LEN + TAG_LEN));
  }

  async writeMessageTwo(payload: Uint8Array = EMPTY): Promise<Uint8Array> {
    if (!this.re || !this.rs) throw new NoiseError("message one wasn't read");
    const e = await (this.options.ephemeral ?? webCryptoEphemeral)();
    this.state.mixHash(e.publicKey);
    this.state.mixKey(await e.dh(this.re));
    this.state.mixKey(await e.dh(this.rs));
    return concat(e.publicKey, this.state.encryptAndHash(payload));
  }

  /** The responder receives with the first key and sends with the second. */
  session(): NoiseSession {
    const [toResponder, toInitiator] = this.state.split();
    return new NoiseSession(toInitiator, toResponder, this.options.rekeyAfterBytes ?? REKEY_AFTER_BYTES);
  }
}

/** An established Direct Link (noise.rs `Session`). Nonces must never repeat: one per link. */
export class NoiseSession {
  private readonly tx = new CipherState();
  private readonly rx = new CipherState();
  private sent = 0;
  private received = 0;
  private buffer: Uint8Array[] = [];
  private buffered = 0;

  constructor(sendKey: Uint8Array, receiveKey: Uint8Array, private readonly rekeyAfter = REKEY_AFTER_BYTES) {
    this.tx.initialize(sendKey);
    this.rx.initialize(receiveKey);
  }

  /** Encrypt one envelope into one or more transport messages, in order. */
  seal(envelope: Uint8Array): Uint8Array[] {
    const count = Math.max(1, Math.ceil(envelope.length / MAX_FRAGMENT));
    const out: Uint8Array[] = [];
    for (let i = 0; i < count; i++) {
      const chunk = envelope.subarray(i * MAX_FRAGMENT, Math.min(envelope.length, (i + 1) * MAX_FRAGMENT));
      const fragment = new Uint8Array(chunk.length + 1);
      fragment[0] = i + 1 === count ? LAST : MORE;
      fragment.set(chunk, 1);
      const message = this.tx.encrypt(EMPTY, fragment);
      this.sent += message.length;
      if (this.sent >= this.rekeyAfter) {
        this.tx.rekey();
        this.sent = 0;
      }
      out.push(message);
    }
    return out;
  }

  /** Decrypt one transport message; returns the envelope it completes, if any. Throws on tampering. */
  open(message: Uint8Array): Uint8Array | undefined {
    if (message.length > MAX_NOISE_MESSAGE) throw new NoiseError("message too large");
    if (message.length <= TAG_LEN) throw new NoiseError("message shorter than its tag");
    const fragment = this.rx.decrypt(EMPTY, message);
    // Count only what decrypted, so both ends rekey after the same message.
    this.received += message.length;
    if (this.received >= this.rekeyAfter) {
      this.rx.rekey();
      this.received = 0;
    }
    const header = fragment[0];
    const body = fragment.subarray(1);
    if (body.length > MAX_FRAGMENT) throw new NoiseError("fragment too large");
    if (this.buffered + body.length > MAX_ENVELOPE) throw new NoiseError("envelope too large");
    if (header === MORE) {
      this.buffer.push(body);
      this.buffered += body.length;
      return undefined;
    }
    if (header !== LAST) throw new NoiseError("unknown fragment header");
    const envelope = this.buffer.length === 0 ? body.slice() : concat(...this.buffer, body);
    this.buffer = [];
    this.buffered = 0;
    return envelope;
  }
}

/** link.rs `Control::decode`: `echo`, `revoked`, or undefined for an RPC frame. */
export function controlOf(envelope: Uint8Array): "echo" | "revoked" | undefined {
  if (envelope.length > 32) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(new TextDecoder().decode(envelope));
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const keys = Object.keys(value);
  if (keys.length !== 1 || keys[0] !== "remote") return undefined;
  const kind = (value as { remote: unknown }).remote;
  return kind === "echo" || kind === "revoked" ? kind : undefined;
}
