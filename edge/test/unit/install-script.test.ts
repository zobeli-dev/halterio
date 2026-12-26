/**
 * Runs the real Cloud install script (src/cloud/install-script.ts) under sh
 * in a temp dir, with `curl`/`sudo`/`systemctl`/`flock`/`uname` stubbed on
 * PATH, to prove what a workflow step retry relies on: re-running converges
 * without re-downloading or restarting, the env file is 0600, and a changed
 * enrollment value (re-provision) rewrites it and restarts the service.
 */
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readlinkSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir, userInfo } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { CLOUD_INSTALL_SCRIPT, installCommand, type SessionEnv } from "../../src/cloud/install-script";
import { RELEASE_VERIFY_SH } from "../../src/release-keys";
import { manifestFor, OPENSSL3, signManifest, TEST_RELEASE_KEY } from "./release-signing";

/** One session's provisioning (the workflow's create env). */
const session = (enroll: string, edge = "https://edge.test", overrides: Partial<SessionEnv> = {}): SessionEnv => ({
  HALTERIO_RUNNER_ENROLL: enroll,
  HALTERIO_EDGE_URL: edge,
  HALTERIO_DEVICE_NAME: "Cloud session",
  HALTERIO_DEVICE_PLATFORM: "cloud",
  HALTERIO_CLOUD_ACCOUNT: "cloud-account-1",
  HALTERIO_CLOUD_CHAT: "chat-1",
  HALTERIO_CLOUD_REPO: "https://github.com/acme/app.git",
  HALTERIO_CLOUD_PATH: "/home/user/app",
  HALTERIO_CLOUD_BRANCH: "main",
  ...overrides
});

let root: string;

const stub = (bin: string, name: string, body: string) => {
  const path = join(bin, name);
  writeFileSync(path, `#!/bin/sh\n${body}\n`);
  chmodSync(path, 0o755);
};

const setup = () => {
  root = mkdtempSync(join(tmpdir(), "halterio-cloud-install-"));
  const bin = join(root, "bin");
  const home = join(root, "home");
  const units = join(root, "units");
  const release = join(root, "release");
  for (const dir of [bin, home, units, join(release, "halterio-1.2.3-linux-x86_64")]) mkdirSync(dir, { recursive: true });
  const fakeHalterio = join(release, "halterio-1.2.3-linux-x86_64", "halterio");
  writeFileSync(fakeHalterio, "#!/bin/sh\necho halterio 1.2.3\n");
  chmodSync(fakeHalterio, 0o755);
  execFileSync("tar", ["-czf", join(release, "halterio.tar.gz"), "-C", release, "halterio-1.2.3-linux-x86_64"]);
  // The signed manifest publish-release.sh would upload for it.
  const manifest = manifestFor("1.2.3", { "halterio-1.2.3-linux-x86_64.tar.gz": readFileSync(join(release, "halterio.tar.gz")) });
  writeFileSync(join(release, "manifest.json"), manifest);
  writeFileSync(join(release, "manifest.json.sig"), signManifest(manifest));
  if (OPENSSL3) symlinkSync(OPENSSL3, join(bin, "openssl"));
  const log = join(root, "calls.log");
  writeFileSync(log, "");
  // curl: the manifest, its signature and the tarball are copied to -o.
  stub(bin, "curl", `echo "curl $*" >> "${log}"
out=""; url=""
while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift 2;; -*) shift;; *) url="$1"; shift;; esac; done
case "$url" in
  */releases/manifest.json) cp "${join(release, "manifest.json")}" "$out" ;;
  */releases/manifest.json.sig) cp "${join(release, "manifest.json.sig")}" "$out" ;;
  */releases/halterio-1.2.3-linux-x86_64.tar.gz) cp "${join(release, "halterio.tar.gz")}" "$out" ;;
  *) exit 22 ;;
esac`);
  stub(bin, "sudo", `"$@"`);
  stub(bin, "systemctl", `echo "systemctl $*" >> "${log}"`);
  stub(bin, "flock", "exit 0");
  stub(bin, "uname", `[ "$1" = "-m" ] && echo x86_64 || /usr/bin/uname "$@"`);
  const script = join(root, "install.sh");
  writeFileSync(script, CLOUD_INSTALL_SCRIPT);
  const run = (enroll: string, keys = TEST_RELEASE_KEY, min = "1.2.3") =>
    execFileSync("sh", [script], {
      env: {
        PATH: `${bin}:/usr/bin:/bin`,
        ...session(enroll),
        HALTERIO_RELEASE_KEYS: keys,
        HALTERIO_RELEASE_MIN: min,
        HALTERIO_CLOUD_HOME: home,
        HALTERIO_CLOUD_UNIT_DIR: units
      },
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"]
    });
  const calls = () => readFileSync(log, "utf8").trim().split("\n").filter(Boolean);
  const clearCalls = () => writeFileSync(log, "");
  return { home, units, release, run, calls, clearCalls };
};

beforeEach(() => {
  root = "";
});
afterEach(() => {
  if (root) rmSync(root, { recursive: true, force: true });
});

// These run the real script under a shell several times: slow on a busy machine.
describe("cloud install script", { timeout: 60_000 }, () => {
  it("is ASCII (it travels base64-encoded via btoa) and carries its idempotency guards", () => {
    expect(/^[\x00-\x7f]*$/.test(CLOUD_INSTALL_SCRIPT)).toBe(true);
    for (const marker of ["#!/bin/sh", "set -eu", "umask 077", "flock 9", 'if [ -x "$dest/halterio" ]', "ln -sfn", "chmod 600", "cmp -s", "systemctl enable", "EnvironmentFile="]) {
      expect(CLOUD_INSTALL_SCRIPT).toContain(marker);
    }
    // C-04: the release comes from the signed manifest, never latest.txt.
    expect(CLOUD_INSTALL_SCRIPT).toContain(RELEASE_VERIFY_SH);
    expect(CLOUD_INSTALL_SCRIPT).toContain('release_check "$tmp/manifest"');
    expect(CLOUD_INSTALL_SCRIPT).not.toContain("latest.txt");
  });

  it.skipIf(!OPENSSL3)("refuses a release whose signature or checksum doesn't check out", () => {
    const { home, release, run } = setup();
    const installed = () => existsSync(join(home, ".halterio", "app", "1.2.3"));
    // Signed by a key it doesn't trust (the pinned production key only).
    expect(() => run("org.user.cloud-1.codeA", "Rf1yCuY7pbjpwdhfz5xSWAvlCAh6Rn1u0G9wk+MB0bw=")).toThrow(/signature doesn't match/);
    expect(installed()).toBe(false);
    // A changed tarball.
    const tarball = join(release, "halterio.tar.gz");
    const good = readFileSync(tarball);
    writeFileSync(tarball, Buffer.concat([good, Buffer.from("x")]));
    expect(() => run("org.user.cloud-1.codeA")).toThrow(/doesn't match the release manifest's checksum/);
    expect(installed()).toBe(false);
    writeFileSync(tarball, good);
    // Signed, but older than the oldest one the edge takes.
    expect(() => run("org.user.cloud-1.codeA", TEST_RELEASE_KEY, "1.10.0")).toThrow(/offers Halterio 1\.2\.3, but 1\.10\.0 is out/);
    expect(installed()).toBe(false);
    // No signature.
    rmSync(join(release, "manifest.json.sig"));
    expect(() => run("org.user.cloud-1.codeA")).toThrow(/signature/);
    expect(installed()).toBe(false);
  });

  it.skipIf(!OPENSSL3)("installs once, converges on re-run, and restarts only on change", () => {
    const { home, units, run, calls, clearCalls } = setup();
    run("org.user.cloud-1.codeA");

    const data = join(home, ".halterio");
    expect(readlinkSync(join(data, "app", "current"))).toBe(join(data, "app", "1.2.3"));
    expect(existsSync(join(data, "app", "1.2.3", "halterio"))).toBe(true);
    const envFile = join(data, "env");
    expect(statSync(envFile).mode & 0o777).toBe(0o600);
    expect(readFileSync(envFile, "utf8")).toBe(
      [
        "HALTERIO_RUNNER_ENROLL=org.user.cloud-1.codeA",
        "HALTERIO_EDGE_URL=https://edge.test",
        'HALTERIO_DEVICE_NAME="Cloud session"',
        "HALTERIO_DEVICE_PLATFORM=cloud",
        "HALTERIO_CLOUD_ACCOUNT=cloud-account-1",
        "HALTERIO_CLOUD_CHAT=chat-1",
        "HALTERIO_CLOUD_REPO=https://github.com/acme/app.git",
        "HALTERIO_CLOUD_PATH=/home/user/app",
        "HALTERIO_CLOUD_BRANCH=main",
        "HALTERIO_AUTO_UPDATE=1",
        `HOME=${home}`,
        ""
      ].join("\n")
    );
    const unit = readFileSync(join(units, "halterio-cloud.service"), "utf8");
    expect(statSync(join(units, "halterio-cloud.service")).mode & 0o777).toBe(0o644);
    expect(unit).toContain(`User=${userInfo().username}`);
    expect(unit).toContain(`WorkingDirectory=${home}`);
    expect(unit).toContain(`EnvironmentFile=${envFile}`);
    expect(unit).toContain(`ExecStart=${join(data, "app", "current", "halterio")} headless`);
    expect(unit).toContain("Restart=always");
    expect(calls().filter((c) => c.startsWith("curl"))).toHaveLength(3);
    expect(calls()).toContain("systemctl restart halterio-cloud.service");

    // A retried step: nothing to download, nothing changed, no restart.
    clearCalls();
    run("org.user.cloud-1.codeA");
    expect(calls().filter((c) => c.startsWith("curl"))).toHaveLength(2); // the manifest and its signature only
    expect(calls()).toContain("systemctl start halterio-cloud.service");
    expect(calls()).not.toContain("systemctl restart halterio-cloud.service");
    expect(calls()).toContain("systemctl enable halterio-cloud.service");

    // A re-provision with a fresh code rewrites the env file and restarts.
    clearCalls();
    run("org.user.cloud-1.codeB");
    expect(readFileSync(envFile, "utf8")).toContain("HALTERIO_RUNNER_ENROLL=org.user.cloud-1.codeB\n");
    expect(statSync(envFile).mode & 0o777).toBe(0o600);
    expect(calls()).toContain("systemctl restart halterio-cloud.service");
  });

  it("builds a quote-safe command and refuses values that could break out", () => {
    const command = installCommand(session("org_1.user_1.cloud-abc.Zm9v-_x", "https://edge.halterio.invalid"));
    expect(command).toContain("HALTERIO_RUNNER_ENROLL='org_1.user_1.cloud-abc.Zm9v-_x'");
    expect(command).toContain("HALTERIO_EDGE_URL='https://edge.halterio.invalid'");
    expect(command).toContain("HALTERIO_CLOUD_REPO='https://github.com/acme/app.git'");
    expect(() => installCommand(session("org.user.dev.co'de", "https://edge.halterio.invalid"))).toThrow();
    expect(() => installCommand(session("org.user.dev.code", "https://edge.halterio.invalid/x'; rm -rf /"))).toThrow();
    expect(() => installCommand(session("org.user.dev.code", "https://edge.test", { HALTERIO_CLOUD_REPO: "https://github.com/a/b'; id" }))).toThrow();
    expect(() => installCommand(session("org.user.dev.code", "https://edge.test", { HALTERIO_CLOUD_PATH: "/home/user/../../etc" }))).toThrow();
    expect(() => installCommand(session("org.user.dev.code", "https://edge.test", { HALTERIO_CLOUD_BRANCH: "main; reboot" }))).toThrow();
    // The pinned keys are the script's default; anything else is passed, validated.
    expect(command).not.toContain("HALTERIO_RELEASE_KEYS");
    expect(() => installCommand(session("org.user.dev.code"), ["x'; id"])).toThrow();
  });

  it.skipIf(!OPENSSL3)("runs end to end through the command wrapper", () => {
    const { home, units } = setup();
    // The keys travel in the command (dev keys under AUTH_MODE=dev).
    const command = installCommand(session("org.user.cloud-1.codeC"), [TEST_RELEASE_KEY]);
    expect(command).toContain(`HALTERIO_RELEASE_KEYS='${TEST_RELEASE_KEY}'`);
    execFileSync("sh", ["-c", command], {
      env: {
        PATH: `${join(root, "bin")}:/usr/bin:/bin`,
        HALTERIO_CLOUD_HOME: home,
        HALTERIO_CLOUD_UNIT_DIR: units
      },
      encoding: "utf8"
    });
    expect(readFileSync(join(home, ".halterio", "env"), "utf8")).toContain("HALTERIO_RUNNER_ENROLL=org.user.cloud-1.codeC\n");
  });
});
