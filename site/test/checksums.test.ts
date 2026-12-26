// The download page's checksums come only from a manifest signed with the release key.
//   cd site && bun test

import { describe, expect, test } from "bun:test";
import { generateKeyPairSync, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { checksumsFrom, RELEASE_PUBLIC_KEYS } from "../checksums";

const { privateKey, publicKey } = generateKeyPairSync("ed25519");
const KEY = (publicKey.export({ format: "der", type: "spki" }) as Buffer).subarray(12).toString("base64");
const signLine = (body: Uint8Array) => sign(null, body, privateKey).toString("base64");

const DOWNLOADS = { macos: (v: string) => `halterio-${v}-macos-arm64.dmg`, windows: (v: string) => `halterio-${v}-windows-x86_64-setup.exe` };
const SHA = "ab".repeat(32);
const manifest = new TextEncoder().encode(
  JSON.stringify({ version: "1.2.3", files: { "halterio-1.2.3-macos-arm64.dmg": { sha256: SHA }, "halterio-1.2.3-windows-x86_64-setup.exe": { sha256: "bad" } } }, null, 2),
);

describe("checksums", () => {
  test("a signed manifest's hashes, per download", () => {
    expect(checksumsFrom(manifest, `${signLine(manifest)}\n`, DOWNLOADS, [KEY])).toEqual({
      version: "1.2.3",
      files: { macos: { name: "halterio-1.2.3-macos-arm64.dmg", sha256: SHA } },
    });
    // Any line may carry the signature (a key rotation signs with two).
    expect(checksumsFrom(manifest, `junk\n${signLine(manifest)}\n`, DOWNLOADS, [KEY])).not.toBeNull();
  });

  test("nothing from a manifest that isn't signed by a trusted key", () => {
    const changed = new TextEncoder().encode(new TextDecoder().decode(manifest).replace("1.2.3", "1.2.4"));
    expect(checksumsFrom(changed, signLine(manifest), DOWNLOADS, [KEY])).toBeNull();
    expect(checksumsFrom(manifest, signLine(manifest), DOWNLOADS)).toBeNull();
    expect(checksumsFrom(manifest, "", DOWNLOADS, [KEY])).toBeNull();
  });

  test("the pinned key is the one the app pins", () => {
    const rust = readFileSync(path.resolve(import.meta.dir, "../../crates/update/src/signing.rs"), "utf8");
    const block = rust.slice(rust.indexOf("pub const PINNED_RELEASE_KEYS"));
    const pinned = block.slice(0, block.indexOf("];")).match(/"[A-Za-z0-9+/]{43}="/g)?.map((key) => key.slice(1, -1));
    expect(pinned).toEqual([...RELEASE_PUBLIC_KEYS]);
  });
});

describe("/download/checksums", () => {
  test("answers 503, never unverified hashes, when the release server can't be reached", async () => {
    const port = 20000 + Math.floor(Math.random() * 20000);
    // An edge that refuses connections: nothing here talks to production.
    const site = Bun.spawn(["bun", "server.ts"], {
      cwd: path.resolve(import.meta.dir, ".."),
      env: { ...process.env, PORT: String(port), NODE_ENV: "production", SESSION_SECRET: "", EDGE: "http://127.0.0.1:9" },
      stdout: "ignore",
      stderr: "ignore",
    });
    try {
      for (let i = 0; i < 100; i++) {
        try {
          if ((await fetch(`http://localhost:${port}/healthz`)).ok) break;
        } catch {}
        await Bun.sleep(50);
      }
      const res = await fetch(`http://localhost:${port}/download/checksums`);
      expect(res.status).toBe(503);
      expect(res.headers.get("cache-control")).toBe("no-store");
      expect(await res.json()).toEqual({ error: "unavailable" });
    } finally {
      site.kill();
    }
  });
});
