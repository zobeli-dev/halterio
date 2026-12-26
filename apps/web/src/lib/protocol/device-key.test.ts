import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { b64url, browserName, deviceIdFor, fingerprint, fromB64url, proofMessage, publishBody, recordOwner } from "./device-key";
import { fixedKeys } from "./device-key.fixed";

/** Written by crates/remote (signing.rs `directory_proof_vectors`); the edge checks the same one. */
const VECTOR = JSON.parse(readFileSync(join(import.meta.dir, "../../../../../crates/remote/tests/vectors/directory-proof.json"), "utf8")) as Record<string, string>;
const unhex = (text: string): Uint8Array => Uint8Array.from(text.match(/../g) ?? [], (b) => parseInt(b, 16));

describe("the directory proof, as the Rust side and the edge make it", () => {
  const keys = fixedKeys(unhex(VECTOR.noisePrivate!), unhex(VECTOR.signingSeed!));

  test("id, keys and message match the vector", () => {
    expect(b64url(keys.noise.publicKey)).toBe(VECTOR.publicKey!);
    expect(b64url(keys.signingPublic)).toBe(VECTOR.signingKey!);
    expect(keys.deviceId).toBe(VECTOR.deviceId!);
    expect(deviceIdFor(keys.noise.publicKey)).toBe(`browser-${fingerprint(keys.noise.publicKey).replace(/-/g, "")}`);
    expect(proofMessage(VECTOR.userId!, { deviceId: keys.deviceId, kind: "browser", publicKey: VECTOR.publicKey!, signingKey: VECTOR.signingKey! })).toBe(VECTOR.message!);
  });

  test("the published entry carries the vector's proof (Ed25519 is deterministic)", async () => {
    const body = await publishBody(keys, VECTOR.userId!, "Chrome on macOS");
    expect(body).toEqual({
      deviceId: VECTOR.deviceId,
      kind: "browser",
      name: "Chrome on macOS",
      platform: "web",
      publicKey: VECTOR.publicKey,
      signingKey: VECTOR.signingKey,
      addresses: [],
      proof: VECTOR.proof,
    });
  });

  test("base64url round-trips", () => {
    const bytes = crypto.getRandomValues(new Uint8Array(33));
    expect(fromB64url(b64url(bytes))).toEqual(bytes);
    expect(fingerprint(new Uint8Array(32))).toMatch(/^[0-9a-f]{4}(-[0-9a-f]{4}){3}$/);
  });
});

describe("browserName", () => {
  test("names the browser and the system", () => {
    const cases: [string, string][] = [
      ["Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36", "Chrome on macOS"],
      ["Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36 Edg/142.0.0.0", "Edge on Windows"],
      ["Mozilla/5.0 (X11; Linux x86_64; rv:145.0) Gecko/20100101 Firefox/145.0", "Firefox on Linux"],
      ["Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.1 Safari/605.1.15", "Safari on macOS"],
      ["Mozilla/5.0 (iPhone; CPU iPhone OS 26_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.1 Mobile/15E148 Safari/604.1", "Safari on iOS"],
      ["Mozilla/5.0 (Linux; Android 16; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Mobile Safari/537.36", "Chrome on Android"],
      ["", "Browser"],
    ];
    for (const [ua, name] of cases) expect(browserName(ua)).toBe(name);
  });
});

test("stored keys belong to the user who made them (WB-4)", () => {
  expect(recordOwner({ userId: "u1" }, "u1")).toBe("mine");
  expect(recordOwner({ userId: "u1" }, "u2")).toBe("other");
  expect(recordOwner({}, "u1")).toBe("unclaimed");
});
