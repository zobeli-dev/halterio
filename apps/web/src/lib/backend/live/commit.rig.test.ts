// `backend.commit` (WA15) against real engines: the rig's scratch git project on engine a.
// Commits and discards for real and checks the result with git. Push and pull requests
// need GitHub, which the rig has no access to: the push goes to a local bare repository,
// and the pull request step's failure (gh can't reach GitHub from the rig) is checked.
// Skipped when the rig is down (scripts/web/dev-rig.sh start).
//
// It leaves the scratch project on `main` with a clean tree; the commits it made stay.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { ChatConfig, CheckoutDiff } from "../../model/types";
import type { KeyValueStorage } from "../../protocol/ids";
import { staticTokenSource } from "../../protocol/token";
import type { ReadableStore } from "../../store";
import type { Backend, SessionHandle } from "../backend";
import { createLiveBackend } from "./index";

interface RigEngine {
  deviceId: string;
  spaceId: string;
  project: string;
}
interface Rig {
  rigDir: string;
  edgeUrl: string;
  edgeWsUrl: string;
  token: string;
  userId: string;
  orgId: string;
  engines: RigEngine[];
}

const SCRIPT = resolve(dirname(fileURLToPath(import.meta.url)), "../../../../../../scripts/web/dev-rig.sh");
const MOCK: ChatConfig = { harness: "mock", model: null, reasoning: null, modelOptions: {}, sandbox: "workspace-write" };

async function loadRig(): Promise<Rig | undefined> {
  if (!existsSync(SCRIPT)) return undefined;
  const env = Bun.spawnSync(["bash", SCRIPT, "env"], { stdout: "pipe", stderr: "pipe" }).stdout.toString();
  const manifest = process.env.HALTERIO_RIG_MANIFEST ?? /HALTERIO_RIG_MANIFEST='([^']+)'/.exec(env)?.[1];
  if (!manifest || !existsSync(manifest)) return undefined;
  const rig = JSON.parse(readFileSync(manifest, "utf8")) as Rig;
  const a = rig.engines?.[0];
  if (!a || !existsSync(join(a.project, ".git"))) return undefined;
  try {
    const status = await fetch(`${rig.edgeUrl}/device/${a.deviceId}/status`, { headers: { authorization: `Bearer ${rig.token}` }, signal: AbortSignal.timeout(2_000) });
    if (!status.ok || ((await status.json()) as { hostConnected?: boolean }).hostConnected !== true) return undefined;
  } catch {
    return undefined;
  }
  return rig;
}

const rig = await loadRig();
/** Each run writes files of its own: earlier runs' commits stay in the scratch project. */
const RUN = Date.now().toString(36);
if (!rig) console.log("commit.rig.test.ts: the rig is down (scripts/web/dev-rig.sh start); skipping");

function git(cwd: string, ...args: string[]): string {
  const run = Bun.spawnSync(["git", ...args], { cwd, stdout: "pipe", stderr: "pipe", env: { ...process.env, GIT_TERMINAL_PROMPT: "0" } });
  if (run.exitCode !== 0) throw new Error(`git ${args.join(" ")}: ${run.stderr.toString()}`);
  return run.stdout.toString().trim();
}

function until<T>(store: ReadableStore<T>, accept: (value: T) => boolean, timeoutMs: number, what: string): Promise<T> {
  return new Promise<T>((done, fail) => {
    const check = () => {
      if (!accept(store.get())) return;
      clearTimeout(timer);
      clearInterval(poll);
      setTimeout(unsubscribe, 50);
      done(store.get());
    };
    const unsubscribe = store.subscribe(check);
    const poll = setInterval(check, 100);
    const timer = setTimeout(() => {
      clearInterval(poll);
      unsubscribe();
      fail(new Error(`timed out waiting for ${what}`));
    }, timeoutMs);
    check();
  });
}

/** The call is refused with `text` in its sentence. */
async function refused(call: Promise<unknown>, text: string): Promise<void> {
  const error = await call.then(
    () => undefined,
    (e: unknown) => e as { message: string; raw?: string },
  );
  if (!error?.message.includes(text)) console.log("refused:", error?.message, "raw:", error?.raw);
  expect(error?.message).toContain(text);
}

/** The working tree's diff once it shows `files` files (the engine notices edits on its own clock). */
async function treeWith(handle: SessionHandle, files: number): Promise<CheckoutDiff> {
  let last = "";
  for (let i = 0; i < 60; i++) {
    const diff = await handle.getDiff();
    if (diff.files.length === files) return diff;
    last = `${diff.cwd}: ${diff.files.map((f) => f.path).join(", ")}`;
    await Bun.sleep(250);
  }
  throw new Error(`the working tree never showed ${files} files (last: ${last})`);
}

describe.skipIf(!rig)("commit API on the rig", () => {
  const r = rig as Rig;
  const a = r?.engines[0] as RigEngine;
  const project = a?.project ?? "";
  const bare = join(r?.rigDir ?? "/nonexistent", "wa15-origin.git");
  let backend: Backend;
  let handle: SessionHandle;
  let chatId = "";
  const keep: (() => void)[] = [];
  /** The session exists and its first turn ended. Each test awaits it (hooks have no timeout of their own). */
  let ready: Promise<void> = Promise.resolve();

  beforeAll(() => {
    ready = setup();
    ready.catch(() => undefined);
  });

  async function setup(): Promise<void> {
    // A clean start: main, nothing uncommitted, no remote.
    git(project, "checkout", "-q", "main");
    git(project, "reset", "-q", "--hard");
    git(project, "clean", "-qfd");
    for (const name of ["origin", "wa15-upstream"]) if (git(project, "remote").split("\n").includes(name)) git(project, "remote", "remove", name);
    if (git(project, "branch", "--list", "wa15/web-commit")) git(project, "branch", "-q", "-D", "wa15/web-commit");
    rmSync(bare, { recursive: true, force: true });
    const storage = new Map<string, string>();
    const memory: KeyValueStorage = { getItem: (k) => storage.get(k) ?? null, setItem: (k, v) => void storage.set(k, v), removeItem: (k) => void storage.delete(k) };
    backend = createLiveBackend({
      tokens: staticTokenSource({ accessToken: r.token, edgeHttp: r.edgeUrl, edgeWs: r.edgeWsUrl, user: { id: r.userId, email: `${r.userId}@rig.test` }, org: { id: r.orgId, name: r.orgId } }),
      storage: memory,
      isOnline: () => true,
    });
    backend.start();
    keep.push(backend.workspace.subscribe(() => {}), backend.connection.subscribe(() => {}));
    backend.setHomeEngine(a.deviceId);
    await until(backend.workspace, (w) => w.loaded && w.projects.some((p) => p.spaces.some((s) => s.id === a.spaceId)), 30_000, "the project");
    await until(backend.connection, (c) => c.home.status === "connected", 30_000, "the home engine");
    const created = await backend.createSession({ prompt: "WA15 commit test", config: MOCK, target: { kind: "project", spaceId: a.spaceId, checkout: { kind: "current" } } });
    chatId = created.chatId;
    handle = backend.session(chatId);
    keep.push(handle.transcript.subscribe(() => {}));
    // The mock agent's turn ends: the host refuses commits while an agent works.
    await until(backend.workspace, (w) => {
      const v = w.byId.get(chatId);
      return v !== undefined && v.nativeIndicator !== "working" && v.nativeIndicator !== "awaitingInput" && v.sendState !== "pending";
    }, 60_000, "the first turn to end");
    await Bun.sleep(500);
  }

  afterAll(() => {
    for (const un of keep) un();
    backend?.dispose();
    try {
      git(project, "checkout", "-q", "main");
      git(project, "reset", "-q", "--hard");
      git(project, "clean", "-qfd");
      for (const name of ["origin", "wa15-upstream"]) if (git(project, "remote").split("\n").includes(name)) git(project, "remote", "remove", name);
      if (git(project, "branch", "--list", "wa15/web-commit")) git(project, "branch", "-q", "-D", "wa15/web-commit");
    } catch (e) {
      console.log(String(e));
    }
    rmSync(bare, { recursive: true, force: true });
  });

  test("commits the working tree it was shown, with the message as written", async () => {
    await ready;
    writeFileSync(join(project, "README.md"), `${readFileSync(join(project, "README.md"), "utf8")}\nCommitted from the web app.\n`);
    mkdirSync(join(project, "notes"), { recursive: true });
    writeFileSync(join(project, "notes", `wa15-${RUN}.md`), "# WA15\n");
    const tree = await treeWith(handle, 2);
    const before = git(project, "rev-parse", "HEAD");
    const out = await backend.commit.commit({ chatId, checkoutId: tree.checkoutId, expectedChecksum: tree.checksum, message: "docs: note the web commit\n\nWritten by commit.rig.test.ts.", then: "commit" });
    expect(out.error).toBeUndefined();
    expect(out.pushed).toBe(false);
    expect(out.branch).toBe("main");
    expect(git(project, "rev-parse", "HEAD")).toBe(out.sha);
    expect(git(project, "rev-parse", "HEAD~1")).toBe(before);
    expect(git(project, "log", "-1", "--format=%s%n%n%b")).toBe("docs: note the web commit\n\nWritten by commit.rig.test.ts.");
    expect(git(project, "show", "--name-only", "--format=", "HEAD").split("\n").sort()).toEqual(["README.md", `notes/wa15-${RUN}.md`]);
    expect(git(project, "status", "--porcelain")).toBe("");
    // History shows it first.
    const history = await backend.commit.history(chatId);
    expect(history.commits[0]?.sha).toBe(out.sha);
    expect(history.commits[0]?.subject).toBe("docs: note the web commit");
    // And the Commit view reads its own changes.
    const shown = await handle.getDiff({ mode: "commit", commitSha: out.sha });
    expect(shown.files.map((f) => f.path).sort()).toEqual(["README.md", `notes/wa15-${RUN}.md`]);
  }, 120_000);

  test("refuses a tree that moved, and a push of main, before committing", async () => {
    await ready;
    writeFileSync(join(project, "index.ts"), `${readFileSync(join(project, "index.ts"), "utf8")}// moved\n`);
    const tree = await treeWith(handle, 1);
    const head = git(project, "rev-parse", "HEAD");
    await refused(backend.commit.commit({ chatId, checkoutId: tree.checkoutId, expectedChecksum: "0".repeat(32), message: "x", then: "commit" }),
      "Couldn’t commit the changes. The changes moved since you opened this. Look them over again.",
    );
    await refused(backend.commit.commit({ chatId, checkoutId: tree.checkoutId, expectedChecksum: tree.checksum, message: "x", then: "push" }),
      "Couldn’t commit the changes. Halterio never pushes the default branch. Commit only, or move the work to a branch of its own.",
    );
    expect(git(project, "rev-parse", "HEAD")).toBe(head);
    expect(git(project, "status", "--porcelain")).toBe("M index.ts");
  }, 120_000);

  test("discards tracked edits and untracked files, and nothing else", async () => {
    await ready;
    writeFileSync(join(project, "scratch.txt"), "untracked\n");
    const tree = await treeWith(handle, 2);
    await refused(backend.commit.discard({ chatId, checkoutId: tree.checkoutId, expectedChecksum: "stale" }), "The changes moved");
    expect(existsSync(join(project, "scratch.txt"))).toBe(true);
    const head = git(project, "rev-parse", "HEAD");
    await backend.commit.discard({ chatId, checkoutId: tree.checkoutId, expectedChecksum: tree.checksum });
    expect(git(project, "status", "--porcelain")).toBe("");
    expect(existsSync(join(project, "scratch.txt"))).toBe(false);
    expect(readFileSync(join(project, "index.ts"), "utf8")).not.toContain("// moved");
    expect(git(project, "rev-parse", "HEAD")).toBe(head);
  }, 120_000);

  test("on a branch: the commit stays when the push fails, then pushes under the branch's own name", async () => {
    await ready;
    git(project, "checkout", "-q", "-b", "wa15/web-commit");
    writeFileSync(join(project, "notes.txt"), `on a branch ${RUN}\n`);
    let tree = await treeWith(handle, 1);
    // No remote: the commit lands, the push fails, and the outcome says so in a sentence.
    const first = await backend.commit.commit({ chatId, checkoutId: tree.checkoutId, expectedChecksum: tree.checksum, message: "chore: a branch commit", then: "push" });
    expect(git(project, "rev-parse", "HEAD")).toBe(first.sha);
    expect(first.branch).toBe("wa15/web-commit");
    expect(first.pushed).toBe(false);
    expect(first.error).toBe("Couldn’t push the branch because this repository has no remote to push to.");

    // A local bare origin: the push lands on wa15/web-commit only, then the pull request
    // step fails because gh can't reach GitHub for a local remote.
    git(r.rigDir, "init", "-q", "--bare", bare);
    git(project, "remote", "add", "origin", bare);
    git(project, "push", "-q", "origin", "main:refs/heads/main");
    const mainOnOrigin = git(bare, "rev-parse", "refs/heads/main");
    writeFileSync(join(project, "notes.txt"), `on a branch, twice ${RUN}\n`);
    tree = await treeWith(handle, 1);
    const second = await backend.commit.commit({ chatId, checkoutId: tree.checkoutId, expectedChecksum: tree.checksum, message: "chore: push it", then: "pullRequest" });
    expect(second.pushed).toBe(true);
    expect(git(bare, "rev-parse", "refs/heads/wa15/web-commit")).toBe(second.sha);
    expect(git(bare, "rev-parse", "refs/heads/main")).toBe(mainOnOrigin);
    expect(second.pullRequestUrl).toBeUndefined();
    expect(second.error).toMatch(/^Couldn’t open the pull request/);
    console.log("pull request step on the rig:", second.error);
  }, 120_000);

  test("a hand-off finds the project checkout of the pull request's repository on the computer", async () => {
    await ready;
    // No GitHub remote: no match.
    expect(await backend.pullRequestHandoff.checkoutRepository(a.deviceId, project, "acme/kestrel-rig")).toBeNull();
    git(project, "remote", "add", "wa15-upstream", "https://github.com/Acme/Kestrel-Rig.git");
    try {
      expect((await backend.pullRequestHandoff.checkoutRepository(a.deviceId, project, "acme/kestrel-rig"))?.toLowerCase()).toBe("acme/kestrel-rig");
      expect(await backend.pullRequestHandoff.checkoutRepository(a.deviceId, project, "acme/other")).toBeNull();
    } finally {
      git(project, "remote", "remove", "wa15-upstream");
    }
    // Only a project or session checkout is read, never any folder.
    const outside = await backend.pullRequestHandoff.checkoutRepository(a.deviceId, r.rigDir, "acme/kestrel-rig").then(
      (v) => ({ value: v }),
      (e: unknown) => ({ error: String(e) }),
    );
    expect("value" in outside && outside.value !== null).toBe(false);
  }, 60_000);
});
