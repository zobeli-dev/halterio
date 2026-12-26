/**
 * Runs the commands that hand an outside call to a Cloud computer
 * (src/cloud/hooks.ts `deliveryCommands`) under a real `sh`, as a provider's
 * exec does, with `halterio` stubbed on PATH: the body arrives byte for byte
 * (binary, quotes, the largest allowed), header values that try to break out
 * of their quotes stay text, the temporary folder is private and gone
 * afterwards, and `deliver`'s exit status is the command's.
 */
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { MAX_HOOK_BODY, deliveryCommands } from "../../src/cloud/hooks";

const HOOK = `whk_${"0f".repeat(16)}`;
let root: string;
let tmp: string;
let bin: string;

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "halterio-hooks-"));
  tmp = join(root, "tmp");
  bin = join(root, "bin");
  mkdirSync(tmp);
  mkdirSync(bin);
  // `halterio automations deliver <hook> --body-file <f> --header …`: keeps
  // its arguments (NUL-separated) and the body, and answers like the CLI.
  const fake = join(bin, "halterio");
  writeFileSync(
    fake,
    `#!/bin/sh
out="${root}"
: > "$out/args"
for a in "$@"; do printf '%s\\0' "$a" >> "$out/args"; done
while [ $# -gt 0 ]; do case "$1" in --body-file) cp "$2" "$out/body"; ls -ld "$(dirname "$2")" > "$out/mode"; shift 2;; *) shift;; esac; done
echo "Ran: run r_1"
exit "\${FAKE_EXIT:-0}"
`
  );
  chmodSync(fake, 0o755);
});

afterEach(() => rmSync(root, { recursive: true, force: true }));

const run = (commands: string[], exit = 0) => {
  let last = { status: -1, stdout: "", stderr: "" };
  for (const command of commands) {
    const r = spawnSync("sh", ["-c", command], {
      env: { PATH: `${bin}:/usr/bin:/bin`, TMPDIR: tmp, FAKE_EXIT: String(exit) },
      cwd: root,
      encoding: "utf8"
    });
    last = { status: r.status ?? -1, stdout: r.stdout, stderr: r.stderr };
    if (last.status !== 0) break;
  }
  return last;
};

const args = () => readFileSync(join(root, "args"), "utf8").split("\0").slice(0, -1);

describe("handing a call to the computer", () => {
  it("delivers the body byte for byte and the headers as text", () => {
    const body = new Uint8Array(70_000).map((_, i) => (i * 31 + 7) % 256);
    body.set(new TextEncoder().encode(`'"; $(touch pwned) \`touch pwned\` \n`), 0);
    const headers: [string, string][] = [
      ["X-GitHub-Event", "issue_comment"],
      ["User-Agent", `x'; touch pwned; echo '`],
      ["X-Hub-Signature-256", "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17"]
    ];
    const commands = deliveryCommands("call1", HOOK, body, headers);
    expect(commands.length).toBe(2);
    const result = run(commands);
    expect(result).toMatchObject({ status: 0, stdout: "Ran: run r_1\n" });
    expect(new Uint8Array(readFileSync(join(root, "body")))).toEqual(body);
    expect(args()).toEqual([
      "automations",
      "deliver",
      HOOK,
      "--body-file",
      join(tmp, "halterio-hook-call1", "body"),
      "--header",
      "X-GitHub-Event: issue_comment",
      "--header",
      `User-Agent: x'; touch pwned; echo '`,
      "--header",
      "X-Hub-Signature-256: sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17"
    ]);
    expect(existsSync(join(root, "pwned"))).toBe(false);
    // Private while it existed, gone afterwards.
    expect(readFileSync(join(root, "mode"), "utf8")).toMatch(/^drwx------/);
    expect(readdirSync(tmp)).toEqual([]);
  });

  it("carries the largest body allowed, and an empty one", () => {
    const big = new Uint8Array(MAX_HOOK_BODY).map((_, i) => (i ^ (i >> 8)) & 0xff);
    expect(run(deliveryCommands("big", HOOK, big, [])).status).toBe(0);
    expect(new Uint8Array(readFileSync(join(root, "body")))).toEqual(big);
    expect(run(deliveryCommands("empty", HOOK, new Uint8Array(0), [])).status).toBe(0);
    expect(readFileSync(join(root, "body")).length).toBe(0);
  });

  it("is safe to run again, and exits with deliver's status", () => {
    const body = new TextEncoder().encode('{"hello":"world"}');
    const commands = deliveryCommands("again", HOOK, body, []);
    expect(run(commands).status).toBe(0);
    expect(run(commands).status).toBe(0);
    expect(readFileSync(join(root, "body"), "utf8")).toBe('{"hello":"world"}');
    const refused = run(commands, 1);
    expect(refused.status).toBe(1);
    expect(readdirSync(tmp)).toEqual([]);
  });
});
