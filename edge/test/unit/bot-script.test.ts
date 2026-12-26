/**
 * Runs the commands that hand a bot task to a Cloud computer
 * (src/bot/bot.ts `taskCommands`) under a real `sh`, with `halterio`
 * stubbed on PATH: the task file arrives byte for byte (quotes, newlines,
 * non-ASCII, the largest request), the folder is gone afterwards, and the
 * CLI's verdict line is what the edge reads.
 */
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, expect, it } from "vitest";
import { MAX_REQUEST_BYTES, buildTask, readTaskDelivery, taskCommands } from "../../src/bot/bot";

let root: string;
let tmp: string;
let bin: string;

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "halterio-bot-"));
  tmp = join(root, "tmp");
  bin = join(root, "bin");
  mkdirSync(tmp);
  mkdirSync(bin);
  const fake = join(bin, "halterio");
  writeFileSync(
    fake,
    `#!/bin/sh
[ "$1 $2 $3" = "bot deliver --task-file" ] || { echo "error: unrecognized subcommand '$1'" >&2; exit 2; }
cp "$4" "${root}/task.json"
echo Accepted
`
  );
  chmodSync(fake, 0o755);
});

afterEach(() => rmSync(root, { recursive: true, force: true }));

it("hands the task file over intact and reads Accepted", () => {
  const request = `it's "quoted" $(rm -rf /) \`x\` é ✓\n`.repeat(400) + "z".repeat(MAX_REQUEST_BYTES);
  const task = buildTask(`tsk_${"c".repeat(32)}`, {
    source: "github",
    conversation: "github:acme/app#7",
    kind: "new",
    title: "t",
    sender: { name: "ada", handle: "ada" },
    request,
    context: [{ label: "Issue #7", text: "'; echo pwned; '" }, { label: "Comment", text: "q".repeat(60_000) }],
    repository: { fullName: "acme/app", url: "https://github.com/acme/app" },
    reply: { source: "github", repository: "acme/app", number: 7, installationId: 1, mention: "ada" }
  }, { url: "https://e/bot/tasks/x/events", token: "tok" });
  const commands = taskCommands(task);
  expect(commands.length).toBeGreaterThan(1);
  let last = { status: -1, stdout: "", stderr: "" };
  for (const command of commands) {
    const r = spawnSync("sh", ["-c", command], { env: { PATH: `${bin}:/usr/bin:/bin`, TMPDIR: tmp }, cwd: root, encoding: "utf8" });
    last = { status: r.status ?? -1, stdout: r.stdout, stderr: r.stderr };
    if (last.status !== 0) break;
  }
  expect(last.status).toBe(0);
  expect(readTaskDelivery({ ...last, exitCode: last.status, timedOut: false })).toEqual({ final: true, taken: true, outcome: "Accepted" });
  expect(JSON.parse(readFileSync(join(root, "task.json"), "utf8"))).toEqual(task);
  expect(readdirSync(tmp)).toEqual([]);
});
