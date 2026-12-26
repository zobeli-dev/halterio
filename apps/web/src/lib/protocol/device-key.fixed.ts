// Device keys from fixed bytes, for tests and the rig: the app's own keys are WebCrypto
// keys that never leave the browser (device-key.ts). @noble/curves is a dev dependency;
// nothing the app ships imports this file.

import { ed25519, x25519 } from "@noble/curves/ed25519.js";
import { deviceIdFor, type DeviceKeyProvider, type DeviceKeys } from "./device-key";
import type { DhKey, EphemeralSource } from "./noise";

/** A `DhKey` over a raw scalar. */
export const scalarDhKey = (privateKey: Uint8Array): DhKey => ({ publicKey: x25519.getPublicKey(privateKey), dh: async (peer) => x25519.getSharedSecret(privateKey, peer) });

/** Random ephemerals without WebCrypto X25519 (Bun has none). */
export const nobleEphemeral: EphemeralSource = async () => scalarDhKey(crypto.getRandomValues(new Uint8Array(32)));

export function fixedKeys(noisePrivate: Uint8Array, signingSeed: Uint8Array): DeviceKeys {
  const noisePublic = x25519.getPublicKey(noisePrivate);
  return {
    deviceId: deviceIdFor(noisePublic),
    noise: scalarDhKey(noisePrivate),
    ephemeral: nobleEphemeral,
    signingPublic: ed25519.getPublicKey(signingSeed),
    sign: async (message) => ed25519.sign(message, signingSeed),
  };
}

/** A provider over fixed keys (random ones by default); `forget` makes a new pair. */
export function fixedDeviceKeys(noisePrivate?: Uint8Array, signingSeed?: Uint8Array): DeviceKeyProvider & { forgotten: number } {
  const make = () => fixedKeys(noisePrivate ?? crypto.getRandomValues(new Uint8Array(32)), signingSeed ?? crypto.getRandomValues(new Uint8Array(32)));
  let keys = make();
  const provider = {
    forgotten: 0,
    load: async (_userId: string) => keys,
    forget: async () => {
      provider.forgotten++;
      noisePrivate = undefined;
      signingSeed = undefined;
      keys = make();
    },
  };
  return provider;
}
