import { SANDBOX_MACHINE_BROKEN, SANDBOX_MACHINE_GONE, SANDBOX_MACHINE_GONE_HINT } from "../../src/cloud/sandboxes";
import { BOAT_BROWSER_STREAM_REPAIR_SCRIPT } from "../../src/cloud/providers/boat-browser-stream";
import { execFile, execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { promisify } from "node:util";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  COMPUTER_INSTALL_SCRIPT,
  COMPUTER_PAIR_SCRIPT,
  DEFAULT_COMPUTER_NAME,
  computerImageCommand,
  computerInstallCommand,
  computerPairCommand,
  COMPUTER_SCOPES,
  SANDBOX_SCOPES,
  computerVaultEnrollCommand,
  offerDeviceId,
  offerHostKey,
  offerLink,
  parseIdle,
  parseInstall,
  startComputerEngine
} from "../../src/cloud/computer-script";

const execFileAsync = promisify(execFile);
import { COMPUTER_NAME } from "../../src/cloud/computers";
import { RELEASE_PUBLIC_KEYS, RELEASE_VERIFY_SH, releaseKeys } from "../../src/release-keys";
import { manifestFor, OPENSSL3, signManifest, TEST_RELEASE_KEY } from "./release-signing";

/** `flock [-n] <fd>` on the caller's open file, for systems without it. */
const PERL_FLOCK = `#!/usr/bin/perl
use Fcntl ":flock";
my $n = $ARGV[0] eq "-n" ? shift @ARGV : "";
open(my $fh, ">&=", $ARGV[0]) or die "flock: $!";
exit(flock($fh, $n ? LOCK_EX | LOCK_NB : LOCK_EX) ? 0 : 1);
`;
const PERL_SETSID = `#!/usr/bin/perl
use POSIX ();
if (getpgrp() == $$) { exit 0 if fork(); }
POSIX::setsid();
exec @ARGV or die "setsid: $!";
`;

const script = (command: string): string => atob(command.match(/printf %s '([^']+)'/)![1]);

describe("computer scripts", () => {
  it("are valid POSIX sh", () => {
    const dir = mkdtempSync(join(tmpdir(), "cc-script-"));
    for (const [name, body] of [
      ["install", COMPUTER_INSTALL_SCRIPT],
      ["pair", COMPUTER_PAIR_SCRIPT],
      ["start", script(startComputerEngine("none"))],
      ["browser-stream-repair", BOAT_BROWSER_STREAM_REPAIR_SCRIPT]
    ] as const) {
      const file = join(dir, `${name}.sh`);
      writeFileSync(file, body);
      execFileSync("sh", ["-n", file]);
    }
  });
  it("refuse values that could break out of the quoting", () => {
    expect(() => computerInstallCommand("https://edge.example", "Cloud computer 2")).not.toThrow();
    expect(() => computerInstallCommand("https://edge.example", "x'; rm -rf ~")).toThrow();
    expect(() => computerInstallCommand("http://edge.example", "Cloud computer")).toThrow();
    expect(() => computerInstallCommand("http://127.0.0.1.edge.example", "Cloud computer")).toThrow();
    // The local edge, for the fake provider's machines.
    expect(computerInstallCommand("http://127.0.0.1:27640", "Cloud computer")).toContain("HALTERIO_RELEASES_URL='http://127.0.0.1:27640'");
    expect(() => computerInstallCommand("https://edge.example/x'y", "Cloud computer")).toThrow();
    expect(() => computerPairCommand("Daniel's Mac")).toThrow();
    expect(computerPairCommand("Daniels Mac")).toContain("HALTERIO_CONTROLLER_NAME='Daniels Mac'");
    // D-05: an offer bound to one directory key.
    const key = "A".repeat(42) + "Q";
    expect(computerPairCommand("Daniels Mac", key)).toContain(`HALTERIO_APPROVE_KEY='${key}'`);
    expect(computerPairCommand("Daniels Mac")).not.toContain("HALTERIO_APPROVE_KEY=");
    expect(() => computerPairCommand("Daniels Mac", "x'; rm -rf ~")).toThrow();
    expect(() => computerPairCommand("Daniels Mac", "short")).toThrow();
    expect(COMPUTER_PAIR_SCRIPT).toContain('${HALTERIO_APPROVE_KEY:+--approve-key "$HALTERIO_APPROVE_KEY"}');
    // A Cloud sandbox's host gets only what the sandbox engine's RPCs need;
    // a Cloud computer's controller keeps every scope.
    expect(COMPUTER_PAIR_SCRIPT).toContain(`--scopes "\${HALTERIO_SCOPES:-${COMPUTER_SCOPES}}"`);
    expect(computerPairCommand("Daniels Mac", key, SANDBOX_SCOPES)).toContain("HALTERIO_SCOPES='observe,terminal'");
    expect(computerPairCommand("Daniels Mac", key)).not.toContain("HALTERIO_SCOPES=");
    expect(() => computerPairCommand("Daniels Mac", key, "observe' ; rm -rf ~")).toThrow();
  });
  it("build the base image with the same installer, pinned and not started", () => {
    const command = computerImageCommand("https://edge.example", "0.5.0");
    expect(script(command)).toBe(COMPUTER_INSTALL_SCRIPT);
    expect(command).toContain("HALTERIO_VERSION='0.5.0' HALTERIO_IMAGE=1 sh");
    // The image's unit names the first computer, so its install doesn't restart the engine.
    expect(DEFAULT_COMPUTER_NAME).toBe(COMPUTER_NAME);
    expect(command).toContain(`HALTERIO_DEVICE_NAME='${COMPUTER_NAME}'`);
    expect(computerInstallCommand("https://edge.example", COMPUTER_NAME)).not.toContain("HALTERIO_IMAGE");
    // Image mode stops after enabling the unit: before any start or Direct Link.
    const stop = COMPUTER_INSTALL_SCRIPT.indexOf('if [ "${HALTERIO_IMAGE:-}" = 1 ]');
    expect(stop).toBeGreaterThan(COMPUTER_INSTALL_SCRIPT.indexOf("systemctl enable"));
    expect(stop).toBeLessThan(COMPUTER_INSTALL_SCRIPT.indexOf("systemctl restart"));
    expect(stop).toBeLessThan(COMPUTER_INSTALL_SCRIPT.indexOf("remote enable"));
    expect(() => computerImageCommand("https://edge.example", "0.5.0'; x")).toThrow();
    expect(() => computerImageCommand("https://edge.example", "latest")).toThrow();
  });
  it("install only signed releases (C-04)", () => {
    expect(COMPUTER_INSTALL_SCRIPT).toContain(RELEASE_VERIFY_SH);
    expect(COMPUTER_INSTALL_SCRIPT).toContain(`release_keys="\${HALTERIO_RELEASE_KEYS:-${RELEASE_PUBLIC_KEYS.join(" ")}}"`);
    expect(COMPUTER_INSTALL_SCRIPT).not.toContain("latest.txt");
    // Production commands rely on the script's pinned default; dev keys are
    // added only under dev auth.
    expect(computerInstallCommand("https://edge.example", COMPUTER_NAME)).not.toContain("HALTERIO_RELEASE_KEYS");
    const dev = "B".repeat(43) + "=";
    expect(releaseKeys({ AUTH_MODE: "workos", RELEASE_DEV_PUBLIC_KEYS: dev })).toEqual([...RELEASE_PUBLIC_KEYS]);
    expect(releaseKeys({ AUTH_MODE: "dev", RELEASE_DEV_PUBLIC_KEYS: `${dev}, junk` })).toEqual([...RELEASE_PUBLIC_KEYS, dev]);
    const keys = releaseKeys({ AUTH_MODE: "dev", RELEASE_DEV_PUBLIC_KEYS: dev });
    expect(computerInstallCommand("https://edge.example", COMPUTER_NAME, { releaseKeys: keys })).toContain(
      `HALTERIO_RELEASE_KEYS='${keys.join(" ")}'`
    );
    expect(() => computerInstallCommand("https://edge.example", COMPUTER_NAME, { releaseKeys: ["x'; id"] })).toThrow();
  });
  it("read the offer line and its host", () => {
    const line = JSON.stringify({ uri: "halterio://pair?v=1&d=dev_123&n=x&s=sec&e=1", code: "ABCD", event: "offer" });
    const link = offerLink(`noise\n${line}\n`);
    expect(link).toBe("halterio://pair?v=1&d=dev_123&n=x&s=sec&e=1");
    expect(offerDeviceId(link!)).toBe("dev_123");
    expect(offerLink('{"event":"expired"}')).toBeUndefined();
    expect(offerDeviceId("halterio://pair?v=1")).toBeUndefined();
    expect(offerHostKey(link!)).toBeUndefined();
    const key = "A".repeat(43);
    expect(offerHostKey(`halterio://pair?v=1&d=x&k=${key}&s=s`)).toBe(key);
    expect(offerHostKey("halterio://pair?v=1&k=short")).toBeUndefined();
  });
  it("read the install report", () => {
    expect(parseInstall("using /x\nhalterio-version 0.5.0\n")).toEqual({ version: "0.5.0" });
    expect(parseInstall("halterio-deferred busy: a turn is running\nhalterio-version 0.4.0")).toEqual({
      version: "0.4.0",
      deferred: "busy: a turn is running"
    });
    expect(parseInstall("installed\n")).toEqual({});
    expect(parseInstall("halterio-version 0.5.0; rm -rf ~\n")).toEqual({});
  });
  it("read the idle report", () => {
    expect(parseIdle('{"busy":true}')).toEqual({ kind: "busy" });
    expect(parseIdle('{"busy":false,"idleSinceMs":5}\n')).toEqual({ kind: "idle", since: 5 });
    expect(parseIdle('{"busy":false,"idleSinceMs":5,"nextRunMs":9}')).toEqual({ kind: "idle", since: 5, nextRunAt: 9 });
    expect(parseIdle('{"busy":false,"idleSinceMs":5,"nextRunMs":"soon"}')).toEqual({ kind: "idle", since: 5 });
    expect(parseIdle('{"unsupported":true}')).toEqual({ kind: "unsupported" });
    expect(parseIdle("error: unknown command")).toEqual({ kind: "unsupported" });
  });
});

/**
 * The installer itself, run under `sh` against a fake machine: HOME and a
 * root for /usr/local/bin and /etc/systemd/system in a temp dir, `sudo`,
 * `systemctl` and `flock` faked on PATH, and fake release tarballs served by
 * a local releases server. Each fake `halterio` logs what it was asked.
 */
// Each test runs the real script several times (curl, tar, a dozen
// processes per run): more than vitest's 5 s default on a busy machine.
describe.skipIf(!OPENSSL3)("the computer installer, run", { timeout: 60_000 }, () => {
  const releases = new Map<string, Buffer>();
  /** Manifests and signatures: not counted as downloads. */
  const metadata = new Map<string, Buffer>();
  let latest = "0.4.0";
  let downloads = 0;
  let server: Server;
  let base = "";
  let work = "";

  const fakeHalterio = (version: string) => `#!/bin/sh
state="$FAKE_STATE"
case "$1" in
  --version) echo "halterio ${version}" ;;
  quiesce)
    echo "${version} quiesce" >>"$state/log"
    code="$(cat "$state/quiesce-exit" 2>/dev/null || echo 0)"
    if [ "$code" = 75 ]; then echo "busy: a turn is running" >&2; fi
    exit "$code" ;;
  headless)
    echo "${version}" >>"$state/starts"
    trap 'echo "${version} stopped" >>"$state/starts"; exit 0' TERM
    while [ ! -f "$state/crash" ]; do sleep 0.1; done
    rm -f "$state/crash"; exit 1 ;;
  remote)
    case "$2" in
      status) if [ "\${3:-}" = --json ]; then cat "$state/remote.json" 2>/dev/null || echo '{"enabled": false}'; fi ;;
      enable)
        echo "${version} remote enable $*" >>"$state/log"
        printf '{\\n  "enabled": true,\\n  "bind": "%s",\\n  "port": 28655,\\n  "listening": true\\n}\\n' "$4" >"$state/remote.json" ;;
    esac ;;
esac
`;

  const publish = (version: string) => {
    const dir = mkdtempSync(join(work, "pkg-"));
    const top = join(dir, `halterio-${version}`);
    mkdirSync(top);
    writeFileSync(join(top, "halterio"), fakeHalterio(version));
    chmodSync(join(top, "halterio"), 0o755);
    const files: Record<string, Buffer> = {};
    for (const arch of ["x86_64", "aarch64"]) {
      const file = join(dir, `${arch}.tar.gz`);
      execFileSync("tar", ["-czf", file, "-C", dir, `halterio-${version}`]);
      files[`halterio-${version}-linux-${arch}.tar.gz`] = readFileSync(file);
      releases.set(`/releases/halterio-${version}-linux-${arch}.tar.gz`, readFileSync(file));
    }
    // The signed manifests publish-release.sh uploads: the newest and this version's own.
    const manifest = manifestFor(version, files);
    for (const name of ["manifest.json", `manifest-${version}.json`]) {
      metadata.set(`/releases/${name}`, Buffer.from(manifest));
      metadata.set(`/releases/${name}.sig`, Buffer.from(signManifest(manifest)));
    }
    latest = version;
  };

  /** A fresh fake machine; `foreign`: a hand-installed halterio on PATH, in
   * a directory of its own, or with `linked` (a `halterio-dev` image's) in
   * /opt/halterio, linked where the installer puts ours. */
  const machine = (foreign?: string, { linked = false } = {}) => {
    const dir = mkdtempSync(join(work, "machine-"));
    const home = join(dir, "home");
    const root = join(dir, "root");
    const state = join(dir, "state");
    const fakes = join(dir, "fakes");
    for (const d of [home, state, fakes, join(root, "usr/local/bin"), join(root, "etc/systemd/system")]) mkdirSync(d, { recursive: true });
    const tool = (name: string, body: string) => {
      writeFileSync(join(fakes, name), `#!/bin/sh\n${body}\n`);
      chmodSync(join(fakes, name), 0o755);
    };
    tool("sudo", 'exec "$@"');
    if (OPENSSL3) symlinkSync(OPENSSL3, join(fakes, "openssl"));
    tool("flock", "exit 0");
    tool("journalctl", "exit 0");
    tool(
      "systemctl",
      `echo "systemctl $*" >>"$FAKE_STATE/log"
case "$1" in
  is-active) [ -f "$FAKE_STATE/active" ]; exit $? ;;
  start | restart) touch "$FAKE_STATE/active" ;;
esac`
    );
    let path = `${fakes}:${join(root, "usr/local/bin")}:/usr/bin:/bin:/usr/sbin:/sbin`;
    const opt = join(dir, "opt/halterio");
    if (foreign && linked) {
      mkdirSync(opt, { recursive: true });
      writeFileSync(join(opt, "halterio"), fakeHalterio(foreign));
      chmodSync(join(opt, "halterio"), 0o755);
      symlinkSync(join(opt, "halterio"), join(root, "usr/local/bin/halterio"));
    } else if (foreign) {
      const own = join(dir, "own-bin");
      mkdirSync(own);
      writeFileSync(join(own, "halterio"), fakeHalterio(foreign));
      chmodSync(join(own, "halterio"), 0o755);
      path = `${own}:${path}`;
    }
    const run = async (extra: Record<string, string> = {}, body = COMPUTER_INSTALL_SCRIPT) => {
      writeFileSync(join(state, "log"), "");
      const script = join(dir, "install.sh");
      writeFileSync(script, body);
      const { stdout } = await execFileAsync("sh", [script], {
        env: {
          HOME: home,
          PATH: path,
          FAKE_STATE: state,
          HALTERIO_ROOT: root,
          HALTERIO_RELEASES_URL: base,
          HALTERIO_DEVICE_NAME: "Cloud computer",
          HALTERIO_RELEASE_KEYS: TEST_RELEASE_KEY,
          HALTERIO_RELEASE_MIN: "0.4.0",
          ...extra
        }
      });
      return { stdout, log: readFileSync(join(state, "log"), "utf8"), report: parseInstall(stdout) };
    };
    const app = join(home, ".halterio/app");
    const local = join(home, ".local/bin");
    const pid = (name: string) => Number(readFileSync(join(home, ".halterio", name), "utf8"));
    return {
      run,
      app,
      current: () => readlinkSync(join(app, "current")),
      versions: () => readdirSync(app).filter((n) => n !== "current").sort(),
      setBusy: (busy: boolean) => writeFileSync(join(state, "quiesce-exit"), busy ? "75" : "0"),
      boot: () => writeFileSync(join(state, "active"), ""),
      unit: () => readFileSync(join(root, "etc/systemd/system/halterio.service"), "utf8"),
      link: () => readlinkSync(join(root, "usr/local/bin/halterio")),
      /** No systemd here: `systemctl` fails if it is ever asked, and flock
       * and setsid are real (perl's, where the system has none). */
      withoutSystemd: () => {
        tool("systemctl", 'echo "systemctl $*" >>"$FAKE_STATE/log"; exit 127');
        mkdirSync(local, { recursive: true });
        for (const [name, body] of [
          ["flock", PERL_FLOCK],
          ["setsid", PERL_SETSID]
        ] as const) {
          rmSync(join(fakes, name), { force: true });
          // The restart loop has its own PATH, which starts at ~/.local/bin.
          for (const at of [fakes, local]) {
            writeFileSync(join(at, name), body);
            chmodSync(join(at, name), 0o755);
          }
        }
      },
      starts: () => (existsSync(join(state, "starts")) ? readFileSync(join(state, "starts"), "utf8").trim().split("\n") : []),
      crash: () => writeFileSync(join(state, "crash"), ""),
      loop: () => readFileSync(join(home, ".halterio/supervise.sh"), "utf8"),
      pid,
      kill: () => {
        for (const name of ["supervise.pid", "engine.pid"]) {
          try {
            process.kill(pid(name), "SIGKILL");
          } catch {
            // already gone
          }
        }
      },
      opt
    };
  };

  beforeAll(async () => {
    work = mkdtempSync(join(tmpdir(), "cc-install-"));
    server = createServer((req, res) => {
      if (req.url === "/releases/latest.txt") return res.end(`${latest}\n`);
      const meta = metadata.get(req.url ?? "");
      if (meta) return res.end(meta);
      const body = releases.get(req.url ?? "");
      if (!body) {
        res.statusCode = 404;
        return res.end();
      }
      downloads++;
      res.end(body);
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  });
  afterAll(() => {
    server.close();
    rmSync(work, { recursive: true, force: true });
  });

  it("moves a base-image machine to each new release, never restarting a busy engine", async () => {
    publish("0.4.0");
    const m = machine();

    // Building the image: installed and enabled, never started.
    const image = await m.run({ HALTERIO_VERSION: "0.4.0", HALTERIO_IMAGE: "1" });
    expect(image.stdout).toContain("installed, not started");
    expect(image.log).not.toMatch(/systemctl (start|restart)|quiesce/);
    expect(m.current()).toBe(join(m.app, "0.4.0"));
    const imageUnit = m.unit();

    // First boot of a machine made from it, still the latest: the image's
    // halterio is ours, nothing restarts, Direct Link turns on.
    m.boot();
    const first = await m.run();
    expect(first.report).toEqual({ version: "0.4.0" });
    expect(first.log).not.toMatch(/restart|quiesce/);
    expect(first.log).toContain("0.4.0 remote enable remote enable --bind 127.0.0.1 --port 28655");
    expect(m.unit()).toBe(imageUnit);
    expect(downloads).toBe(1);

    // A new release: downloaded, the running engine quiesced, switched,
    // restarted; Direct Link already on, so not turned on again (that would
    // drop every connection).
    publish("0.5.0");
    const update = await m.run();
    expect(update.report).toEqual({ version: "0.5.0" });
    expect(update.log).toContain("0.4.0 quiesce");
    expect(update.log).toContain("systemctl restart halterio.service");
    expect(update.log).not.toContain("remote enable");
    expect(m.current()).toBe(join(m.app, "0.5.0"));
    expect(m.unit()).toBe(imageUnit);

    // Nothing new: nothing happens.
    const again = await m.run();
    expect(again.report).toEqual({ version: "0.5.0" });
    expect(again.log).not.toMatch(/restart|quiesce|remote enable/);

    // A busy engine keeps its release; the download waits for the next run.
    publish("0.6.0");
    m.setBusy(true);
    const busy = await m.run();
    expect(busy.report).toEqual({ version: "0.5.0", deferred: "busy: a turn is running" });
    expect(busy.log).not.toContain("restart");
    expect(m.current()).toBe(join(m.app, "0.5.0"));
    const fetched = downloads;

    // Idle again: switched without downloading twice; only the release
    // before it is kept.
    m.setBusy(false);
    const later = await m.run();
    expect(later.report).toEqual({ version: "0.6.0" });
    expect(later.log).toContain("systemctl restart halterio.service");
    expect(downloads).toBe(fetched);
    expect(m.versions()).toEqual(["0.5.0", "0.6.0"]);
  });

  it("never goes back to an older release, unless that one was asked for", async () => {
    publish("0.6.0");
    publish("0.10.0");
    const m = machine();
    await m.run();
    expect(m.current()).toBe(join(m.app, "0.10.0"));
    // The bucket offers an old release again, with its real signature.
    publish("0.6.0");
    const old = await m.run();
    expect(old.stdout).toContain("keeping 0.10.0: the release server offers the older 0.6.0");
    expect(old.report).toEqual({ version: "0.10.0" });
    expect(old.log).not.toMatch(/restart|quiesce/);
    expect(m.current()).toBe(join(m.app, "0.10.0"));
    expect((await m.run({ HALTERIO_VERSION: "0.6.0" })).report).toEqual({ version: "0.6.0" });
    // A machine with nothing yet refuses one older than the edge knows of.
    const fresh = machine();
    await expect(fresh.run({ HALTERIO_RELEASE_MIN: "0.10.0" })).rejects.toThrow(/offers Halterio 0\.6\.0, but 0\.10\.0 is out/);
    expect(existsSync(join(fresh.app, "0.6.0"))).toBe(false);
  });

  it("writes a sandbox's id into its engine's unit, and nothing into a computer's", async () => {
    publish("0.6.2");
    const computer = machine();
    await computer.run();
    expect(computer.unit()).not.toContain("HALTERIO_CLOUD_SANDBOX");
    const sandbox = machine();
    await sandbox.run({ HALTERIO_DEVICE_NAME: "Cloud sandbox", HALTERIO_CLOUD_SANDBOX: "sb-1234-abcd" });
    expect(sandbox.unit()).toContain('Environment="HALTERIO_DEVICE_NAME=Cloud sandbox"\nEnvironment=HALTERIO_CLOUD_SANDBOX=sb-1234-abcd\n');
    await expect(machine().run({ HALTERIO_CLOUD_SANDBOX: "sb-1; rm -rf ~" })).rejects.toThrow();
    expect(() => computerInstallCommand("https://edge.example", "Cloud sandbox", { sandboxId: "sb-1'; x" })).toThrow();
    expect(computerInstallCommand("https://edge.example", "Cloud sandbox", { sandboxId: "sb-ab-12" })).toContain("HALTERIO_CLOUD_SANDBOX='sb-ab-12'");
    // The host engine reads how a lost machine's messages end.
    expect(SANDBOX_MACHINE_GONE.endsWith(SANDBOX_MACHINE_GONE_HINT)).toBe(true);
    expect(SANDBOX_MACHINE_BROKEN.endsWith(SANDBOX_MACHINE_GONE_HINT)).toBe(true);
    expect(SANDBOX_MACHINE_GONE_HINT).toBe("Delete it and make a new one.");
  });

  it("starts a fresh machine on the latest release", async () => {
    publish("0.6.1");
    const m = machine();
    const run = await m.run();
    expect(run.report).toEqual({ version: "0.6.1" });
    expect(run.log).not.toContain("quiesce");
    expect(run.log).toContain("0.6.1 remote enable");
    expect(m.unit()).toContain(`ExecStart=${join(dirname(dirname(dirname(m.app))), "root/usr/local/bin/halterio")} headless`);
  });

  it("leaves a hand-installed halterio alone and reports its version", async () => {
    const m = machine("0.3.9-dev");
    const before = downloads;
    const run = await m.run();
    expect(run.stdout).toContain("using ");
    expect(run.report).toEqual({ version: "0.3.9-dev" });
    expect(downloads).toBe(before);
    // Even on an explicit Update: it isn't where ours goes.
    const update = await m.run({ HALTERIO_ADOPT: "1" });
    expect(update.report).toEqual({ version: "0.3.9-dev" });
    expect(downloads).toBe(before);
  });

  it("keeps a dev image's build at a start and moves it to the release on Update", async () => {
    publish("0.7.0");
    const m = machine("0.6.0-dev", { linked: true });
    m.boot();
    const before = downloads;

    // A start: the dev build is used as it is.
    const start = await m.run();
    expect(start.stdout).toContain("using ");
    expect(start.report).toEqual({ version: "0.6.0-dev" });
    expect(m.link()).toBe(join(m.opt, "halterio"));
    expect(downloads).toBe(before);
    const unit = m.unit();

    // Update while a turn runs: downloaded, but the dev build keeps
    // running and keeps its link.
    m.setBusy(true);
    const busy = await m.run({ HALTERIO_ADOPT: "1" });
    expect(busy.report).toEqual({ version: "0.6.0-dev", deferred: "busy: a turn is running" });
    expect(busy.log).toContain("0.6.0-dev quiesce");
    expect(busy.log).not.toContain("restart");
    expect(m.link()).toBe(join(m.opt, "halterio"));

    // Update when idle: quiesced through the dev build, then the release
    // takes the link and the engine restarts on it. Same unit; the dev
    // build's files stay.
    m.setBusy(false);
    const update = await m.run({ HALTERIO_ADOPT: "1" });
    expect(update.report).toEqual({ version: "0.7.0" });
    expect(update.log).toContain("0.6.0-dev quiesce");
    expect(update.log).toContain("systemctl restart halterio.service");
    expect(m.link()).toBe(join(m.app, "current/halterio"));
    expect(m.current()).toBe(join(m.app, "0.7.0"));
    expect(m.unit()).toBe(unit);
    expect(existsSync(join(m.opt, "halterio"))).toBe(true);
    expect(downloads).toBe(before + 1);

    // From then on it is ours: a start follows releases.
    const again = await m.run();
    expect(again.report).toEqual({ version: "0.7.0" });
    expect(again.log).not.toMatch(/restart|quiesce/);
  });

  it("installs nothing whose signature or checksum doesn't check out", async () => {
    publish("0.8.0");
    const m = machine();
    // Only the pinned production key: the test signature doesn't verify.
    await expect(m.run({ HALTERIO_RELEASE_KEYS: RELEASE_PUBLIC_KEYS.join(" ") })).rejects.toThrow(/signature doesn't match/);
    // A changed tarball (for either architecture this runs on).
    const tarballs = ["x86_64", "aarch64"].map((arch) => `/releases/halterio-0.8.0-linux-${arch}.tar.gz`);
    const good = tarballs.map((key) => releases.get(key)!);
    tarballs.forEach((key, i) => releases.set(key, Buffer.concat([good[i], Buffer.from("x")])));
    await expect(m.run()).rejects.toThrow(/doesn't match the release manifest's checksum/);
    tarballs.forEach((key, i) => releases.set(key, good[i]));
    // A version manifest that says another version.
    metadata.set("/releases/manifest-0.8.1.json", metadata.get("/releases/manifest-0.8.0.json")!);
    metadata.set("/releases/manifest-0.8.1.json.sig", metadata.get("/releases/manifest-0.8.0.json.sig")!);
    await expect(m.run({ HALTERIO_VERSION: "0.8.1", HALTERIO_IMAGE: "1" })).rejects.toThrow(/not 0.8.1/);
    expect(existsSync(join(m.app, "0.8.0"))).toBe(false);
    // Unsigned.
    metadata.delete("/releases/manifest.json.sig");
    await expect(m.run()).rejects.toThrow(/signature/);
    expect(existsSync(join(m.app, "0.8.0"))).toBe(false);
  });

  it("runs the engine under its own restart loop where there is no systemd", async () => {
    publish("0.9.0");
    const m = machine();
    m.withoutSystemd();
    const none = { HALTERIO_SUPERVISOR: "none", HALTERIO_LINK_BIND: "0.0.0.0" };
    try {
      // Started once, detached from the command, on every address.
      const first = await m.run({ ...none, HALTERIO_CLOUD_SANDBOX: "sb-12-ab" });
      expect(first.report).toEqual({ version: "0.9.0" });
      expect(first.log).toContain("remote enable --bind 0.0.0.0 --port 28655");
      expect(first.log).not.toContain("systemctl");
      await expect.poll(m.starts).toEqual(["0.9.0"]);
      expect(m.loop()).toContain('export HALTERIO_DEVICE_NAME="Cloud computer"\nexport HALTERIO_CLOUD_SANDBOX=sb-12-ab\n');
      const loop = m.pid("supervise.pid");

      // Again: the same loop, the same engine, Direct Link untouched.
      const again = await m.run({ ...none, HALTERIO_CLOUD_SANDBOX: "sb-12-ab" });
      expect(again.log).not.toMatch(/quiesce|remote enable/);
      expect(m.pid("supervise.pid")).toBe(loop);
      expect(m.starts()).toEqual(["0.9.0"]);

      // A crash: started again by the same loop.
      m.crash();
      await expect.poll(m.starts, { timeout: 15_000 }).toEqual(["0.9.0", "0.9.0"]);
      expect(m.pid("supervise.pid")).toBe(loop);

      // A new release while busy waits; when idle the old engine is asked,
      // ends by itself, and one new loop runs the new one.
      publish("0.9.1");
      m.setBusy(true);
      const busy = await m.run({ ...none, HALTERIO_CLOUD_SANDBOX: "sb-12-ab" });
      expect(busy.report).toEqual({ version: "0.9.0", deferred: "busy: a turn is running" });
      expect(m.pid("supervise.pid")).toBe(loop);
      m.setBusy(false);
      const update = await m.run({ ...none, HALTERIO_CLOUD_SANDBOX: "sb-12-ab" });
      expect(update.report).toEqual({ version: "0.9.1" });
      expect(update.log).toContain("0.9.0 quiesce");
      await expect.poll(m.starts).toEqual(["0.9.0", "0.9.0", "0.9.0 stopped", "0.9.1"]);
      expect(m.pid("supervise.pid")).not.toBe(loop);

      // The machine stopped and came back: the pid file is stale, nothing
      // runs, and the start command brings the engine back, once.
      m.kill();
      const start = script(startComputerEngine("none"));
      await m.run({}, start);
      await expect.poll(() => m.starts().length).toBe(5);
      const resumed = m.pid("supervise.pid");
      await m.run({}, start);
      expect(m.pid("supervise.pid")).toBe(resumed);
      expect(m.starts().at(-1)).toBe("0.9.1");
      expect(m.starts()).toHaveLength(5);
    } finally {
      m.kill();
    }
  });

  it("asks a provider's machine for what it has", () => {
    const plain = computerInstallCommand("https://edge.example", COMPUTER_NAME);
    expect(plain).not.toMatch(/HALTERIO_SUPERVISOR=|HALTERIO_LINK_BIND=/);
    expect(computerInstallCommand("https://edge.example", COMPUTER_NAME, { host: { supervisor: "none", linkBind: "all" } })).toContain(
      "HALTERIO_SUPERVISOR=none HALTERIO_LINK_BIND=0.0.0.0 sh"
    );
    expect(startComputerEngine("systemd")).toContain("systemctl start halterio.service");
  });

  it("asks for adoption only on an explicit Update", () => {
    expect(computerInstallCommand("https://edge.example", COMPUTER_NAME)).not.toContain("HALTERIO_ADOPT");
    expect(computerInstallCommand("https://edge.example", COMPUTER_NAME, { adopt: true })).toContain("HALTERIO_ADOPT=1 sh");
  });
});

describe("computerVaultEnrollCommand", () => {
  const code = "A".repeat(43);
  it("passes the one-time enrollment and the edge to `halterio vault-enroll`", () => {
    expect(computerVaultEnrollCommand(`org_1.user_1.cloud-abc.${code}`, "https://edge.test")).toBe(
      `HALTERIO_VAULT_ENROLL='org_1.user_1.cloud-abc.${code}' HALTERIO_VAULT_EDGE='https://edge.test' halterio vault-enroll`
    );
  });
  it("refuses anything that could break out of the quotes", () => {
    expect(() => computerVaultEnrollCommand(`org_1.user_1.cloud-abc.${code}'; rm -rf /`, "https://edge.test")).toThrow();
    expect(() => computerVaultEnrollCommand(`org_1.user_1.laptop.${code}`, "https://edge.test")).toThrow();
    expect(() => computerVaultEnrollCommand(`org_1.user_1.cloud-abc.${code}`, "https://edge.test/'x")).toThrow();
  });
});
