/**
 * A throwaway release signing key for the installer tests, and the OpenSSL 3
 * the installers need to check signatures (Homebrew's on a Mac, whose
 * /usr/bin/openssl is LibreSSL).
 */
import { spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { existsSync } from "node:fs";

const { privateKey, publicKey } = generateKeyPairSync("ed25519");

/** The test key's raw public half, base64, as the installers take it. */
export const TEST_RELEASE_KEY = (publicKey.export({ format: "der", type: "spki" }) as Buffer).subarray(12).toString("base64");

/** A `manifest.json.sig` for `manifest` made with the test key. */
export const signManifest = (manifest: string | Buffer): string => `${sign(null, Buffer.from(manifest), privateKey).toString("base64")}\n`;

/** The `manifest.json` publish-release.sh would write for `files`. */
export const manifestFor = (version: string, files: Record<string, Buffer>): string => {
  const entries = Object.fromEntries(
    Object.entries(files).map(([name, body]) => [name, { sha256: createHash("sha256").update(body).digest("hex") }])
  );
  return JSON.stringify({ version, files: entries }, null, 2);
};

/** An OpenSSL that can verify Ed25519 (`pkeyutl -rawin`), if this machine has one. */
export const OPENSSL3: string | undefined = ["/opt/homebrew/bin/openssl", "/usr/local/opt/openssl@3/bin/openssl", "/usr/bin/openssl"].find(
  (bin) => {
    if (!existsSync(bin)) return false;
    // The help text goes to stderr, with exit 0 or 1 depending on the version.
    const { stdout, stderr } = spawnSync(bin, ["pkeyutl", "-help"], { encoding: "utf8" });
    return `${stdout}${stderr}`.includes("rawin");
  }
);
if (!OPENSSL3) console.warn("no OpenSSL 3 here: the installer runs that check release signatures are skipped");
