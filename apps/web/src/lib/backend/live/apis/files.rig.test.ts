// The Files API against real engines: the local rig of scripts/web/dev-rig.sh (a local edge
// in dev auth and two headless engines on the mock agent). Skipped when the rig is down.
// It works in a folder of its own inside engine a's scratch project, and removes it after.
//
//   scripts/web/dev-rig.sh start
//   cd apps/web && bun test src/lib/backend/live/apis/files.rig.test.ts

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { ChatConfig } from "../../../model/types";
import type { KeyValueStorage } from "../../../protocol/ids";
import { staticTokenSource } from "../../../protocol/token";
import type { ReadableStore } from "../../../store";
import type { FilesTarget, GitStatusState } from "../../apis/files";
import { BackendError, type Backend } from "../../backend";
import { createLiveBackend } from "../index";

interface RigEngine {
  name: string;
  deviceId: string;
  spaceId: string;
  project: string;
}
interface Rig {
  edgeUrl: string;
  edgeWsUrl: string;
  token: string;
  userId: string;
  orgId: string;
  engines: RigEngine[];
}

const SCRIPT = resolve(dirname(fileURLToPath(import.meta.url)), "../../../../../../../scripts/web/dev-rig.sh");

async function loadRig(): Promise<Rig | undefined> {
  if (!existsSync(SCRIPT)) return undefined;
  let manifest = process.env.HALTERIO_RIG_MANIFEST;
  if (!manifest) {
    const run = Bun.spawnSync(["bash", SCRIPT, "env"], { stdout: "pipe", stderr: "pipe" });
    manifest = /HALTERIO_RIG_MANIFEST='([^']+)'/.exec(run.stdout.toString())?.[1];
  }
  if (!manifest || !existsSync(manifest)) return undefined;
  const rig = JSON.parse(readFileSync(manifest, "utf8")) as Rig;
  if (!Array.isArray(rig.engines) || rig.engines.length < 1) return undefined;
  try {
    const health = await fetch(`${rig.edgeUrl}/health`, { signal: AbortSignal.timeout(2_000) });
    if (!health.ok) return undefined;
    const a = rig.engines[0] as RigEngine;
    const status = await fetch(`${rig.edgeUrl}/device/${a.deviceId}/status`, { headers: { authorization: `Bearer ${rig.token}` }, signal: AbortSignal.timeout(2_000) });
    if (!status.ok || ((await status.json()) as { hostConnected?: boolean }).hostConnected !== true) return undefined;
  } catch {
    return undefined;
  }
  return rig;
}

const rig = await loadRig();
if (!rig) console.log("files.rig.test.ts: the rig is down (scripts/web/dev-rig.sh start); skipping");

const MOCK: ChatConfig = { harness: "mock", model: null, reasoning: null, modelOptions: {}, sandbox: "workspace-write" };

function memoryStorage(): KeyValueStorage {
  const map = new Map<string, string>();
  return { getItem: (k) => map.get(k) ?? null, setItem: (k, v) => void map.set(k, v), removeItem: (k) => void map.delete(k) };
}

function until<T>(store: ReadableStore<T>, accept: (value: T) => boolean, timeoutMs: number, what: string): Promise<T> {
  return new Promise<T>((resolvePromise, reject) => {
    let done = false;
    const finish = (fn: () => void) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      clearInterval(poll);
      setTimeout(unsubscribe, 50);
      fn();
    };
    const check = () => {
      const value = store.get();
      if (accept(value)) finish(() => resolvePromise(value));
    };
    const unsubscribe = store.subscribe(check);
    const poll = setInterval(check, 100);
    const timer = setTimeout(() => finish(() => reject(new Error(`timed out waiting for ${what}; last value: ${JSON.stringify(store.get())?.slice(0, 800)}`))), timeoutMs);
    check();
  });
}

function git(cwd: string, ...args: string[]): string {
  const run = Bun.spawnSync(["git", "-C", cwd, ...args], { stdout: "pipe", stderr: "pipe" });
  if (run.exitCode !== 0) throw new Error(`git ${args.join(" ")}: ${run.stderr.toString()}`);
  return run.stdout.toString();
}

/** A 1×1 PNG. */
const PNG = Uint8Array.from(atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="), (c) => c.charCodeAt(0));

describe.skipIf(!rig)("Files API on the rig", () => {
  const r = rig as Rig;
  const a = r?.engines[0] as RigEngine;
  const folder = `web-files-${Date.now().toString(36)}`;
  const abs = (p: string) => join(a.project, folder, p);
  let backend: Backend;
  let target: FilesTarget;
  const keep: (() => void)[] = [];
  /** Set up by beforeAll; each test waits for it (a hook's own timeout is too short for a session to start). */
  let ready: Promise<void> = Promise.resolve();

  beforeAll(() => {
    ready = setUp();
    ready.catch(() => undefined);
  });

  async function setUp(): Promise<void> {
    mkdirSync(abs("src"), { recursive: true });
    writeFileSync(abs("src/greet.ts"), 'export const greet = (name: string) => `Hello, ${name}`;\n');
    writeFileSync(abs("notes.md"), "# Notes\n");
    writeFileSync(abs("pixel.png"), PNG);
    writeFileSync(abs("blob.bin"), Uint8Array.from([0x7f, 0x45, 0x4c, 0x46, 0, 0, 1, 2, 3]));
    git(a.project, "add", folder);
    git(a.project, "-c", "user.name=rig", "-c", "user.email=rig@rig.test", "commit", "-q", "-m", `files test ${folder}`);
    // Not committed: large files stay out of the scratch repository's history.
    writeFileSync(abs("big.log"), `${"0123456789abcdef ".repeat(4)}\n`.repeat(30_000));
    writeFileSync(abs("huge.log"), Buffer.alloc(9 * 1024 * 1024, 0x61));

    backend = createLiveBackend({
      tokens: staticTokenSource({ accessToken: r.token, edgeHttp: r.edgeUrl, edgeWs: r.edgeWsUrl, user: { id: r.userId, email: `${r.userId}@rig.test` }, org: { id: r.orgId, name: r.orgId } }),
      storage: memoryStorage(),
      isOnline: () => true,
    });
    backend.start();
    keep.push(backend.workspace.subscribe(() => {}), backend.connection.subscribe(() => {}));
    backend.setHomeEngine(a.deviceId);
    await until(backend.workspace, (w) => w.loaded && w.projects.some((p) => p.spaces.some((s) => s.id === a.spaceId)), 30_000, "the project");
    await until(backend.connection, (c) => c.home.status === "connected", 30_000, "the home engine");
    const created = await backend.createSession({ prompt: `files rig test ${folder}`, config: MOCK, target: { kind: "project", spaceId: a.spaceId, checkout: { kind: "current" } } });
    target = { chatId: created.chatId, deviceId: created.deviceId };
  }

  afterAll(() => {
    for (const un of keep) un();
    backend?.dispose();
    try {
      git(a.project, "rm", "-rq", "--cached", folder);
      git(a.project, "-c", "user.name=rig", "-c", "user.email=rig@rig.test", "commit", "-q", "-m", `remove ${folder}`);
    } catch {
      // Already gone.
    }
    rmSync(join(a.project, folder), { recursive: true, force: true });
  });

  test("browses the checkout a directory at a time", async () => {
    await ready;
    const root = await backend.files.list(target, "");
    expect(root.checkoutId).toBeTruthy();
    expect(root.entries.some((e) => e.path === folder && e.kind === "directory")).toBe(true);
    const inside = await backend.files.list(target, folder);
    const byName = new Map(inside.entries.map((e) => [e.name, e]));
    expect(byName.get("src")?.kind).toBe("directory");
    expect(byName.get("notes.md")?.kind).toBe("file");
    expect(byName.get("big.log")?.size).toBeGreaterThan(1024 * 1024);
    const failed = await backend.files.list(target, `${folder}/nope`).catch((e: unknown) => e);
    expect(failed).toBeInstanceOf(BackendError);
    expect((failed as BackendError).message.startsWith("Couldn’t list the folder")).toBe(true);
  }, 90_000);

  test("finds a file by name through the engine's search", async () => {
    await ready;
    let found = false;
    for (let i = 0; i < 20 && !found; i++) {
      const matches = await backend.files.search(target, "greet.ts");
      found = matches.some((m) => m.path === `${folder}/src/greet.ts`);
      if (!found) await Bun.sleep(300);
    }
    expect(found).toBe(true);
  }, 30_000);

  test("opens, edits and saves a file; the change shows in git on the computer", async () => {
    await ready;
    const path = `${folder}/src/greet.ts`;
    const file = await backend.files.read(target, path);
    expect(file.text).toContain("Hello");
    expect(file.readOnlyReason).toBeUndefined();
    expect(file.contentHash).toBeTruthy();
    const git0 = backend.files.gitStatus(target);
    keep.push(git0.subscribe(() => {}));
    const text = `${file.text}export const bye = () => "Bye";\n`;
    const outcome = await backend.files.write(target, {
      path,
      text,
      expectedCheckoutId: file.checkoutId,
      expectedContentHash: file.contentHash as string,
      encoding: "utf8",
      lineEnding: "lf",
    });
    expect(outcome.status).toBe("written");
    expect(readFileSync(abs("src/greet.ts"), "utf8")).toBe(text);
    expect(git(a.project, "status", "--porcelain", "--", folder)).toContain(` M ${folder}/src/greet.ts`);
    const status = await until(
      git0,
      (s: GitStatusState) => s.status === "ready" && s.files.some((f) => f.path === path && f.worktree === "modified"),
      20_000,
      "git status with the edit",
    );
    expect(status.status).toBe("ready");
  }, 40_000);

  test("a save over a file that changed on the computer is a conflict and writes nothing", async () => {
    await ready;
    const path = `${folder}/notes.md`;
    const file = await backend.files.read(target, path);
    writeFileSync(abs("notes.md"), "# Notes\n\nChanged on the computer.\n");
    const outcome = await backend.files.write(target, {
      path,
      text: "# Notes\n\nMine.\n",
      expectedCheckoutId: file.checkoutId,
      expectedContentHash: file.contentHash as string,
      encoding: "utf8",
      lineEnding: "lf",
    });
    expect(outcome.status).toBe("conflict");
    expect(outcome.status === "conflict" && outcome.reason).toBe("changed");
    expect(readFileSync(abs("notes.md"), "utf8")).toContain("Changed on the computer.");
  }, 30_000);

  test("large files are read-only, and very large ones come without text", async () => {
    await ready;
    const big = await backend.files.read(target, `${folder}/big.log`);
    expect(big.size).toBeGreaterThan(1024 * 1024);
    expect(big.readOnlyReason).toBe("tooLarge");
    expect(big.text?.length).toBe(big.size);
    const huge = await backend.files.read(target, `${folder}/huge.log`);
    expect(huge.readOnlyReason).toBe("tooLarge");
    expect(huge.text).toBeUndefined();
    expect(huge.truncated).toBe(true);
  }, 30_000);

  test("binary files come without text; images come as bytes", async () => {
    await ready;
    const bin = await backend.files.read(target, `${folder}/blob.bin`);
    expect(bin.readOnlyReason).toBe("binary");
    expect(bin.text).toBeUndefined();
    const png = await backend.files.read(target, `${folder}/pixel.png`);
    const blob = await backend.files.readImage(target, `${folder}/pixel.png`, png.checkoutId);
    expect(blob.type).toBe("image/png");
    expect(new Uint8Array(await blob.arrayBuffer())).toEqual(PNG);
  }, 30_000);

  test("a missing file is a sentence, not the engine's error", async () => {
    await ready;
    const failed = await backend.files.read(target, `${folder}/missing.txt`).catch((e: unknown) => e);
    expect(failed).toBeInstanceOf(BackendError);
    expect((failed as BackendError).message).toBe("Couldn’t open the file because it wasn’t found.");
  }, 20_000);
});
