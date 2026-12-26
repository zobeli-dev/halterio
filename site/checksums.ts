// Release checksums for the download page (SC-7): the edge's manifest.json, shown only when
// its signature (manifest.json.sig) verifies against Halterio's release key, so the page can
// never show a hash the release key didn't sign. The same keys are pinned in the app
// (crates/update/src/signing.rs) and the installers (edge/src/release-keys.ts).

import { createPublicKey, verify } from "node:crypto";

export const RELEASE_PUBLIC_KEYS: readonly string[] = [
  "Rf1yCuY7pbjpwdhfz5xSWAvlCAh6Rn1u0G9wk+MB0bw=",
  // Backup, kept offline (review F1-7).
  "YC/k+nmGrenOJz1bhClfUspr48hU7FuFN2EIXaqtCGI=",
];

// SPKI DER for an Ed25519 key: a fixed 12-byte prefix, then the raw 32-byte key.
const SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex");

export interface Checksums {
  version: string;
  /** Download id (the /download/<id> route) → file name and sha256. */
  files: Record<string, { name: string; sha256: string }>;
}

/** Whether one line of `signature` is a valid signature of `manifest` by one of `keys`. */
export function signedBy(manifest: Uint8Array, signature: string, keys: readonly string[]): boolean {
  const publicKeys = keys.map((key) => createPublicKey({ key: Buffer.concat([SPKI_PREFIX, Buffer.from(key, "base64")]), format: "der", type: "spki" }));
  for (const line of signature.split(/\r?\n/).map((l) => l.trim()).filter(Boolean)) {
    const sig = Buffer.from(line, "base64");
    if (sig.length !== 64) continue;
    if (publicKeys.some((key) => verify(null, manifest, key, sig))) return true;
  }
  return false;
}

/** The download page's checksums from a signed manifest; null when it isn't signed by `keys`. */
export function checksumsFrom(
  manifest: Uint8Array,
  signature: string,
  downloads: Record<string, (version: string) => string>,
  keys: readonly string[] = RELEASE_PUBLIC_KEYS,
): Checksums | null {
  if (!signedBy(manifest, signature, keys)) return null;
  const parsed = JSON.parse(new TextDecoder().decode(manifest)) as { version?: unknown; files?: Record<string, { sha256?: unknown }> };
  if (typeof parsed.version !== "string" || !/^\d+\.\d+\.\d+([-+][\w.]+)?$/.test(parsed.version)) return null;
  const files: Checksums["files"] = {};
  for (const [id, name] of Object.entries(downloads)) {
    const file = name(parsed.version);
    const sha256 = parsed.files?.[file]?.sha256;
    if (typeof sha256 === "string" && /^[0-9a-f]{64}$/i.test(sha256)) files[id] = { name: file, sha256: sha256.toLowerCase() };
  }
  return { version: parsed.version, files };
}
