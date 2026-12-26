// The terminal API against real PTYs: the local rig of scripts/web/dev-rig.sh (a local
// edge in dev auth and headless engines; scripts/web/rig.local.env picks a private rig).
// Skipped when the rig is down. Everything below is the code the browser runs, over real
// WebSockets through the account relay, to a real login shell in the session's checkout.
//
//   scripts/web/dev-rig.sh start
//   cd apps/web && bun test src/lib/backend/live/terminal.rig.test.ts
//
// The flap test stops and starts the rig's edge; it leaves the rig running.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { ChatConfig } from "../../model/types";
import type { KeyValueStorage } from "../../protocol/ids";
import { staticTokenSource } from "../../protocol/token";
import type { ReadableStore } from "../../store";
import type { TerminalAttachment, TerminalEvent } from "../apis/terminal";
import type { Backend, BackendError } from "../backend";
import { TerminalController, type EmulatorLike } from "../../../ui/surfaces/terminal/controller";
import { createLiveBackend } from "./index";

interface RigEngine {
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

const SCRIPT = resolve(dirname(fileURLToPath(import.meta.url)), "../../../../../../scripts/web/dev-rig.sh");
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function rigCommand(args: string[]): { ok: boolean; out: string } {
  const run = Bun.spawnSync(["bash", SCRIPT, ...args], { env: process.env, stdout: "pipe", stderr: "pipe" });
  return { ok: run.exitCode === 0, out: `${run.stdout.toString()}${run.stderr.toString()}` };
}

async function loadRig(): Promise<Rig | undefined> {
  if (!existsSync(SCRIPT)) return undefined;
  const manifest = process.env.HALTERIO_RIG_MANIFEST ?? /HALTERIO_RIG_MANIFEST='([^']+)'/.exec(rigCommand(["env"]).out)?.[1];
  if (!manifest || !existsSync(manifest)) return undefined;
  const rig = JSON.parse(readFileSync(manifest, "utf8")) as Rig;
  if (!Array.isArray(rig.engines) || rig.engines.length < 1) return undefined;
  try {
    const health = await fetch(`${rig.edgeUrl}/health`, { signal: AbortSignal.timeout(2_000) });
    if (!health.ok) return undefined;
    const engine = rig.engines[0] as RigEngine;
    const status = await fetch(`${rig.edgeUrl}/device/${engine.deviceId}/status`, { headers: { authorization: `Bearer ${rig.token}` }, signal: AbortSignal.timeout(2_000) });
    if (!status.ok || ((await status.json()) as { hostConnected?: boolean }).hostConnected !== true) return undefined;
  } catch {
    return undefined;
  }
  return rig;
}

const rig = await loadRig();
if (!rig) console.log("terminal.rig.test.ts: the rig is down (scripts/web/dev-rig.sh start); skipping");

const MOCK: ChatConfig = { harness: "mock", model: null, reasoning: null, modelOptions: {}, sandbox: "workspace-write" };

function memoryStorage(): KeyValueStorage {
  const map = new Map<string, string>();
  return { getItem: (k) => map.get(k) ?? null, setItem: (k, v) => void map.set(k, v), removeItem: (k) => void map.delete(k) };
}

function backendFor(r: Rig): Backend {
  const backend = createLiveBackend({
    tokens: staticTokenSource({ accessToken: r.token, edgeHttp: r.edgeUrl, edgeWs: r.edgeWsUrl, user: { id: r.userId, email: `${r.userId}@rig.test` }, org: { id: r.orgId, name: r.orgId } }),
    storage: memoryStorage(),
    isOnline: () => true,
  });
  backend.start();
  return backend;
}

function until<T>(store: ReadableStore<T>, accept: (value: T) => boolean, timeoutMs: number, what: string): Promise<T> {
  return new Promise<T>((res, reject) => {
    const check = () => {
      const v = store.get();
      if (accept(v)) {
        clearTimeout(timer);
        clearInterval(poll);
        setTimeout(un, 50);
        res(v);
      }
    };
    const un = store.subscribe(check);
    const poll = setInterval(check, 100);
    const timer = setTimeout(() => {
      clearInterval(poll);
      un();
      reject(new Error(`timed out waiting for ${what}`));
    }, timeoutMs);
    check();
  });
}

const enc = new TextEncoder();
const dec = new TextDecoder();

/** One attachment's output, as text, with helpers to wait for it. */
class Screen {
  text = "";
  bytes = 0;
  seqs: number[] = [];
  exit: number | undefined;
  down: { error: BackendError; willRetry: boolean }[] = [];
  opens = 0;
  attachment: TerminalAttachment | undefined;
  private readonly decoder = new TextDecoder();

  constructor(backend: Backend, chatId: string, id: string, after = 0) {
    let last = after;
    this.attachment = backend.terminal.attach(chatId, id, () => last, {
      onOpen: () => this.opens++,
      onEvent: (e: TerminalEvent) => {
        this.seqs.push(e.seq);
        last = e.seq;
        if (e.type === "data") {
          this.bytes += e.data.length;
          this.text += this.decoder.decode(e.data, { stream: true });
          // Keep the tail only: a flood must not grow this without bound.
          if (this.text.length > 400_000) this.text = this.text.slice(-200_000);
        } else this.exit = e.exitCode;
      },
      onDown: (error, willRetry) => this.down.push({ error, willRetry }),
    });
  }

  async waitFor(test: string | RegExp | (() => boolean), timeoutMs = 15_000): Promise<void> {
    const ok = () => (typeof test === "function" ? test() : typeof test === "string" ? this.text.includes(test) : test.test(this.text));
    const end = Date.now() + timeoutMs;
    while (!ok()) {
      if (Date.now() > end) throw new Error(`timed out waiting for ${String(test)}; tail: ${JSON.stringify(this.text.slice(-400))}`);
      await sleep(25);
    }
  }

  stop(): void {
    this.attachment?.stop();
  }
}

describe.skipIf(!rig)("terminals on the rig (real PTY)", () => {
  const r = rig as Rig;
  const a = r?.engines[0] as RigEngine;
  let backend: Backend;
  let chatId = "";
  let cwd = "";
  const open: string[] = [];

  beforeAll(async () => {
    backend = backendFor(r);
    backend.setHomeEngine(a.deviceId);
    await until(backend.workspace, (w) => w.loaded && w.projects.some((p) => p.spaces.some((s) => s.id === a.spaceId)), 30_000, "the project");
    await until(backend.connection, (c) => c.home.status === "connected", 30_000, "the home engine");
    const created = await backend.createSession({ prompt: "terminal test", config: MOCK, target: { kind: "project", spaceId: a.spaceId, checkout: { kind: "current" } } });
    chatId = created.chatId;
    await until(backend.workspace, (w) => w.byId.has(chatId), 30_000, "the session row");
    cwd = backend.workspace.get().byId.get(chatId)?.chat.cwd ?? "";
  });

  afterAll(async () => {
    for (const id of open) await backend.terminal.close(chatId, id).catch(() => {});
    backend?.dispose();
    const up = rigCommand(["start"]);
    if (!up.ok) console.log(up.out);
  });

  const newShell = async (size = { cols: 100, rows: 30 }) => {
    const info = await backend.terminal.open(chatId, size);
    open.push(info.id);
    return info;
  };
  const type = (id: string, text: string) => backend.terminal.write(chatId, id, enc.encode(text));

  test("opens a shell in the session's checkout: echo and pwd", async () => {
    const info = await newShell();
    expect(info.id).not.toBe("");
    expect(cwd).not.toBe("");
    const screen = new Screen(backend, chatId, info.id);
    await type(info.id, "echo hello-$((6*7))\r");
    await screen.waitFor("hello-42");
    await type(info.id, "pwd -P\r");
    // The checkout, whatever symlinks (/tmp → /private/tmp) are on the way.
    const physical = cwd.replace(/^\/tmp\//, "/private/tmp/");
    await screen.waitFor(physical);
    screen.stop();
  }, 30_000);

  test("resizes the PTY", async () => {
    const info = await newShell({ cols: 80, rows: 24 });
    const screen = new Screen(backend, chatId, info.id);
    await type(info.id, "stty size\r");
    await screen.waitFor(/\b24 80\b/);
    await backend.terminal.resize(chatId, info.id, { cols: 132, rows: 40 });
    await type(info.id, "stty size\r");
    await screen.waitFor(/\b40 132\b/);
    screen.stop();
  }, 30_000);

  test("runs an alternate-screen program and comes back", async () => {
    const info = await newShell();
    const screen = new Screen(backend, chatId, info.id);
    await type(info.id, "TERM=xterm-256color less /etc/hosts\r");
    await screen.waitFor("\x1b[?1049h");
    await type(info.id, "q");
    await screen.waitFor("\x1b[?1049l");
    await type(info.id, "echo back-$((1+1))\r");
    await screen.waitFor("back-2");
    screen.stop();
  }, 30_000);

  test("reattaches with the backlog, as a reload does, and resumes after a seq", async () => {
    const info = await newShell();
    const first = new Screen(backend, chatId, info.id);
    await type(info.id, "echo before-reload-$((2*3))\r");
    await first.waitFor("before-reload-6");
    const lastSeen = first.seqs.at(-1) ?? 0;
    first.stop();

    // A new page: another backend, a fresh screen from seq 0.
    const other = backendFor(r);
    try {
      other.setHomeEngine(a.deviceId);
      await until(other.workspace, (w) => w.byId.has(chatId), 30_000, "the session in the second backend");
      const reload = new Screen(other, chatId, info.id);
      await reload.waitFor("before-reload-6");
      // The backlog starts at the beginning and arrives in order.
      expect(reload.seqs[0]).toBe(1);
      expect(reload.seqs).toEqual([...reload.seqs].sort((x, y) => x - y));
      await other.terminal.write(chatId, info.id, enc.encode("echo after-reload-$((3*3))\r"));
      await reload.waitFor("after-reload-9");
      reload.stop();
    } finally {
      other.dispose();
    }

    // Resuming after the last seq seen replays only what came since.
    const resumed = new Screen(backend, chatId, info.id, lastSeen);
    await resumed.waitFor("after-reload-9");
    expect(resumed.text).not.toContain("before-reload-6");
    expect(resumed.seqs[0]).toBe(lastSeen + 1);
    resumed.stop();
  }, 60_000);

  test("survives a relay flap without losing or repeating output", async () => {
    const info = await newShell();
    const screen = new Screen(backend, chatId, info.id);
    await type(info.id, "echo flap-one\r");
    await screen.waitFor("flap-one");
    // Output produced while the edge is down: the engine keeps it and replays it after.
    await type(info.id, "sleep 3; echo flap-two-$((5*5))\r");
    expect(rigCommand(["stop-edge"]).ok).toBe(true);
    await sleep(4_000);
    expect(rigCommand(["start"]).ok).toBe(true);
    await screen.waitFor("flap-two-25", 60_000);
    expect(screen.down.length).toBeGreaterThan(0);
    expect(screen.down.every((d) => d.willRetry)).toBe(true);
    // No item twice, none missing.
    const seqs = screen.seqs;
    expect(new Set(seqs).size).toBe(seqs.length);
    for (let i = 1; i < seqs.length; i++) expect(seqs[i]).toBe((seqs[i - 1] as number) + 1);
    screen.stop();
  }, 120_000);

  test("a large output flood stays bounded in a slow emulator and the shell stays usable", async () => {
    const info = await newShell();
    // An emulator that parses 400 KB/s at most, so the stream outruns it.
    const pending: { bytes: number; done?: () => void }[] = [];
    let pendingMax = 0;
    let parsedText = "";
    const emulator: EmulatorLike = {
      cols: 100,
      rows: 30,
      reset() {},
      write(data, done) {
        const bytes = typeof data === "string" ? data.length : data.length;
        pending.push({ bytes, done });
        parsedText += typeof data === "string" ? data : dec.decode(data);
        if (parsedText.length > 200_000) parsedText = parsedText.slice(-100_000);
      },
    };
    // A chunk bigger than one tick's budget leaves a debt for the next ticks, so the rate
    // holds however the engine sizes its chunks.
    let budget = 0;
    const parser = setInterval(() => {
      budget = Math.min(budget + 20_000, 20_000); // per 50 ms
      while (budget > 0 && pending.length > 0) {
        const head = pending.shift() as { bytes: number; done?: () => void };
        budget -= head.bytes;
        head.done?.();
      }
    }, 50);
    const c = new TerminalController({ api: backend.terminal, chatId, emulator, onTerminalId: () => {}, onWriteFailed: () => {} });
    let paused = 0;
    const watch = setInterval(() => {
      pendingMax = Math.max(pendingMax, c.backlogBytes);
      if (c.streamPaused) paused++;
    }, 20);
    try {
      c.attachTo(info.id);
      await sleep(500);
      c.input("seq 1 400000; echo flood-done-$((4*4))\r", true);
      const end = Date.now() + 90_000;
      while (!parsedText.includes("flood-done-16")) {
        if (Date.now() > end) throw new Error(`flood never finished; tail ${JSON.stringify(parsedText.slice(-200))}`);
        await sleep(50);
      }
      // Bounded: the stream paused instead of queueing the whole flood (about 2.7 MB).
      expect(pendingMax).toBeLessThan(2 * 1024 * 1024 + 512 * 1024);
      expect(paused).toBeGreaterThan(0);
      // And the shell still answers.
      c.input("echo still-here\r", true);
      const end2 = Date.now() + 20_000;
      while (!parsedText.includes("still-here")) {
        if (Date.now() > end2) throw new Error("the shell did not answer after the flood");
        await sleep(50);
      }
      console.log(`flood: most unparsed output at once ${(pendingMax / 1024).toFixed(0)} KiB; paused in ${paused} samples`);
    } finally {
      clearInterval(parser);
      clearInterval(watch);
      c.dispose();
    }
  }, 120_000);

  test("closing ends the shell: the stream ends for good and writes fail", async () => {
    const info = await newShell();
    const screen = new Screen(backend, chatId, info.id);
    await type(info.id, "echo closing\r");
    await screen.waitFor("closing");
    await backend.terminal.close(chatId, info.id);
    open.splice(open.indexOf(info.id), 1);
    await screen.waitFor(() => screen.down.length > 0 || screen.exit !== undefined, 15_000);
    const again = new Screen(backend, chatId, info.id);
    await again.waitFor(() => again.down.some((d) => !d.willRetry), 15_000);
    expect(again.down.find((d) => !d.willRetry)?.error.code).toBe("notFound");
    await expect(type(info.id, "echo nope\r")).rejects.toMatchObject({ code: "notFound" });
    screen.stop();
    again.stop();
  }, 30_000);

  test("exit ends the stream with the exit code", async () => {
    const info = await newShell();
    const screen = new Screen(backend, chatId, info.id);
    await screen.waitFor(() => screen.seqs.length > 0 || screen.opens > 0, 10_000);
    await type(info.id, "exit 3\r");
    await screen.waitFor(() => screen.exit !== undefined, 15_000);
    expect(screen.exit).toBe(3);
    screen.stop();
  }, 30_000);
});
