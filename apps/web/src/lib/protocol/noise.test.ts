// Replays crates/remote/tests/vectors/noise-ik.json, a transcript the Rust host's Noise
// code (snow) wrote from fixed keys: the TypeScript initiator must write the client's
// messages byte for byte and open the host's. X25519 runs on @noble/curves here (Bun's
// WebCrypto has no X25519 deriveBits); the browser runs the same code over WebCrypto.

import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { x25519 } from "@noble/curves/ed25519.js";
import { blake2s } from "@noble/hashes/blake2.js";
import { controlOf, IkInitiator, IkResponder, MAX_FRAGMENT, NoiseError, NoiseSession, RESUME_PATTERN, RESUME_PRELUDE, type DhKey } from "./noise";

interface Sealed {
  from: "client" | "host";
  envelope: { text: string } | { pattern: { len: number; seed: number } };
  messages?: string[];
  messageLengths?: number[];
  messageBlake2s?: string[];
}
interface Vector {
  pattern: string;
  prologue: string;
  clientStaticPrivate: string;
  clientStaticPublic: string;
  hostStaticPrivate: string;
  hostStaticPublic: string;
  clientEphemeralPrivate: string;
  hostEphemeralPrivate: string;
  messageOne: string;
  messageTwo: string;
  handshakeHash: string;
  rekeyAfterBytes: number;
  maxFragment: number;
  transport: Sealed[];
}

const VECTOR = JSON.parse(readFileSync(join(import.meta.dir, "../../../../../crates/remote/tests/vectors/noise-ik.json"), "utf8")) as Vector;

export const unhex = (text: string): Uint8Array => Uint8Array.from(text.match(/../g) ?? [], (b) => parseInt(b, 16));
export const hex = (bytes: Uint8Array): string => [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");

/** A `DhKey` over a raw scalar (tests only: the app's keys never leave WebCrypto). */
export function scalarKey(privateKey: Uint8Array): DhKey {
  return { publicKey: x25519.getPublicKey(privateKey), dh: async (peer) => x25519.getSharedSecret(privateKey, peer) };
}

const patternBytes = (len: number, seed: number): Uint8Array => Uint8Array.from({ length: len }, (_, i) => (i * 7 + seed) % 251);
const envelopeOf = (e: Sealed["envelope"]): Uint8Array => ("text" in e ? new TextEncoder().encode(e.text) : patternBytes(e.pattern.len, e.pattern.seed));

async function handshake(): Promise<{ initiator: IkInitiator; session: NoiseSession }> {
  const initiator = new IkInitiator({
    s: scalarKey(unhex(VECTOR.clientStaticPrivate)),
    rs: unhex(VECTOR.hostStaticPublic),
    prologue: new TextEncoder().encode(VECTOR.prologue),
    ephemeral: async () => scalarKey(unhex(VECTOR.clientEphemeralPrivate)),
    rekeyAfterBytes: VECTOR.rekeyAfterBytes,
  });
  expect(hex(await initiator.writeMessageOne())).toBe(VECTOR.messageOne);
  expect((await initiator.readMessageTwo(unhex(VECTOR.messageTwo))).length).toBe(0);
  expect(hex(initiator.handshakeHash)).toBe(VECTOR.handshakeHash);
  return { initiator, session: initiator.session() };
}

describe("Noise IK against the Rust host's transcript", () => {
  test("the vector is the one this code speaks", () => {
    expect(VECTOR.pattern).toBe(RESUME_PATTERN);
    expect(VECTOR.prologue).toBe(RESUME_PRELUDE);
    expect(VECTOR.maxFragment).toBe(MAX_FRAGMENT);
    expect(hex(scalarKey(unhex(VECTOR.clientStaticPrivate)).publicKey)).toBe(VECTOR.clientStaticPublic);
  });

  test("writes message one and reads message two byte for byte", async () => {
    await handshake();
  });

  test("seals the client's envelopes and opens the host's, across fragments and rekeys", async () => {
    const { session } = await handshake();
    for (const step of VECTOR.transport) {
      const envelope = envelopeOf(step.envelope);
      if (step.from === "client") {
        const messages = session.seal(envelope);
        if (step.messages) expect(messages.map(hex)).toEqual(step.messages);
        else {
          expect(messages.map((m) => m.length)).toEqual(step.messageLengths!);
          expect(messages.map((m) => hex(blake2s(m)))).toEqual(step.messageBlake2s!);
        }
      } else {
        const messages = step.messages!.map(unhex);
        let opened: Uint8Array | undefined;
        for (const m of messages) {
          expect(opened).toBeUndefined();
          opened = session.open(m);
        }
        expect(opened).toEqual(envelope);
      }
    }
  });

  test("the test responder plays the Rust host: it reads message one and writes message two byte for byte", async () => {
    const responder = new IkResponder({
      s: scalarKey(unhex(VECTOR.hostStaticPrivate)),
      prologue: new TextEncoder().encode(VECTOR.prologue),
      ephemeral: async () => scalarKey(unhex(VECTOR.hostEphemeralPrivate)),
      rekeyAfterBytes: VECTOR.rekeyAfterBytes,
    });
    expect((await responder.readMessageOne(unhex(VECTOR.messageOne))).length).toBe(0);
    expect(hex(responder.remoteStatic!)).toBe(VECTOR.clientStaticPublic);
    expect(hex(await responder.writeMessageTwo())).toBe(VECTOR.messageTwo);
    expect(hex(responder.handshakeHash)).toBe(VECTOR.handshakeHash);
    // And seals the host's envelopes as snow did.
    const host = responder.session();
    const client = (await handshake()).session;
    for (const step of VECTOR.transport) {
      const envelope = envelopeOf(step.envelope);
      if (step.from === "host") expect(host.seal(envelope).map(hex)).toEqual(step.messages!);
      else {
        let opened: Uint8Array | undefined;
        for (const m of client.seal(envelope)) opened = host.open(m);
        expect(opened).toEqual(envelope);
      }
    }
  });

  test("a flipped byte fails the session", async () => {
    const { session } = await handshake();
    session.seal(envelopeOf(VECTOR.transport[0]!.envelope));
    const hostEcho = unhex(VECTOR.transport[1]!.messages![0]!);
    hostEcho[3] = hostEcho[3]! ^ 1;
    expect(() => session.open(hostEcho)).toThrow(NoiseError);
  });

  test("a host without the expected key fails message two", async () => {
    const impostor = new IkInitiator({
      s: scalarKey(unhex(VECTOR.clientStaticPrivate)),
      rs: x25519.getPublicKey(blake2s(new TextEncoder().encode("someone else"))),
      prologue: new TextEncoder().encode(VECTOR.prologue),
      ephemeral: async () => scalarKey(unhex(VECTOR.clientEphemeralPrivate)),
    });
    await impostor.writeMessageOne();
    await expect(impostor.readMessageTwo(unhex(VECTOR.messageTwo))).rejects.toThrow(NoiseError);
  });
});

describe("NoiseSession framing", () => {
  test("envelopes of every size come back whole, in order, across rekeys", () => {
    const a = crypto.getRandomValues(new Uint8Array(32));
    const b = crypto.getRandomValues(new Uint8Array(32));
    const sender = new NoiseSession(a, b, 70_000);
    const receiver = new NoiseSession(b, a, 70_000);
    for (const len of [0, 1, MAX_FRAGMENT - 1, MAX_FRAGMENT, MAX_FRAGMENT + 1, 3 * MAX_FRAGMENT + 7]) {
      const envelope = patternBytes(len, len % 200);
      const messages = sender.seal(envelope);
      expect(messages.length).toBe(Math.max(1, Math.ceil(len / MAX_FRAGMENT)));
      let opened: Uint8Array | undefined;
      for (const m of messages) {
        expect(opened).toBeUndefined();
        opened = receiver.open(m);
      }
      expect(opened).toEqual(envelope);
    }
  });

  test("a replayed message fails", () => {
    const a = new Uint8Array(32).fill(1);
    const b = new Uint8Array(32).fill(2);
    const sender = new NoiseSession(a, b);
    const receiver = new NoiseSession(b, a);
    const [m] = sender.seal(new TextEncoder().encode("hi"));
    receiver.open(m!);
    expect(() => receiver.open(m!)).toThrow(NoiseError);
  });
});

describe("controlOf", () => {
  const enc = (s: string) => new TextEncoder().encode(s);
  test("reads the two controls and nothing else", () => {
    expect(controlOf(enc('{"remote":"echo"}'))).toBe("echo");
    expect(controlOf(enc('{"remote":"revoked"}'))).toBe("revoked");
    for (const text of ['{"id":1,"method":"WatchChats"}', '{"remote":"echo","id":1}', '{"remote":"shell"}', "", "[]"]) {
      expect(controlOf(enc(text))).toBeUndefined();
    }
  });
});
