// The cross-language directory proof (crates/remote/tests/vectors/directory-proof.json,
// written by crates/remote signing.rs; the web app checks it too): the edge builds the same
// message and accepts the same proof, here for a browser.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { parsePublish, proofMessage, verifyProof } from "../../src/account-devices";

const vector = JSON.parse(
  readFileSync(join(__dirname, "../../../crates/remote/tests/vectors/directory-proof.json"), "utf8")
) as Record<string, string>;

describe("the directory proof vector", () => {
  it("is the message the edge builds", () => {
    expect(proofMessage(vector.userId!, { deviceId: vector.deviceId!, kind: vector.kind!, publicKey: vector.publicKey!, signingKey: vector.signingKey! })).toBe(vector.message);
  });

  it("is a proof the edge accepts for that user only", async () => {
    const parsed = parsePublish({ deviceId: vector.deviceId, kind: "browser", name: "Chrome on macOS", platform: "web", publicKey: vector.publicKey, signingKey: vector.signingKey, proof: vector.proof });
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) return;
    expect(await verifyProof(vector.userId!, parsed.value)).toBe(true);
    expect(await verifyProof("someone-else", parsed.value)).toBe(false);
    expect(await verifyProof(vector.userId!, { ...parsed.value, kind: "computer" })).toBe(false);
  });
});
