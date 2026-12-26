/**
 * The release keys and checks the installers use stay equal everywhere they
 * are written down: the app (crates/update/src/signing.rs), the Cloud
 * scripts (src/release-keys.ts) and the public install.sh (a copy).
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { RELEASE_KEYS_SH, RELEASE_MIN_VERSION, RELEASE_PUBLIC_KEYS, RELEASE_VERIFY_SH } from "../../src/release-keys";

const repo = join(__dirname, "..", "..", "..");

describe("release keys", () => {
  it("are the keys the app pins", () => {
    const rust = readFileSync(join(repo, "crates/update/src/signing.rs"), "utf8");
    const block = rust.slice(rust.indexOf("pub const PINNED_RELEASE_KEYS"));
    const pinned = block.slice(0, block.indexOf("];")).match(/"[A-Za-z0-9+/]{43}="/g)?.map((key) => key.slice(1, -1));
    expect(pinned).toEqual([...RELEASE_PUBLIC_KEYS]);
    for (const key of RELEASE_PUBLIC_KEYS) expect(Buffer.from(key, "base64")).toHaveLength(32);
  });

  it("are checked by install.sh exactly as by the Cloud scripts", () => {
    const installSh = readFileSync(join(__dirname, "..", "..", "src", "install.sh"), "utf8");
    expect(installSh).toContain(`${RELEASE_KEYS_SH}\n${RELEASE_VERIFY_SH}`);
    expect(installSh).toContain('release_manifest "$BASE" manifest.json "$tmp"');
    expect(installSh).toContain('release_check "$tmp/manifest" "$file" "$tmp/$file"');
    expect(installSh).not.toContain('curl -fsSL "$BASE/releases/latest.txt"');
  });

  it("the installers' oldest release is the newest one, or the one before it", () => {
    // The changelog's newest version may not be published yet, so the one
    // before it is fine too. Failing here: set RELEASE_MIN_VERSION (and
    // install.sh's copy) to the last published release.
    const changelog = readFileSync(join(repo, "CHANGELOG.md"), "utf8");
    const versions = [...changelog.matchAll(/^## (\d+\.\d+\.\d+)\s*$/gm)].map((m) => m[1]);
    expect(versions.length).toBeGreaterThan(2);
    expect(versions.slice(0, 2)).toContain(RELEASE_MIN_VERSION);
  });
});
