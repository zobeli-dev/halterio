// Side chats (WA14) against real engines: the rig of scripts/web/dev-rig.sh. Skipped when
// the rig is down. It forks a session the way the launcher's Side chat does
// (`backend.sideChat.fork`, `ForkSideChat`) and runs a turn in the fork; and it starts an
// empty side chat the way the list's New side chat does (its rules in
// src/ui/surfaces/side-chat/logic.ts), runs a turn on the mock agent with a question in it,
// answers it. Both are read back from a second backend, as after a reload.
//
//   scripts/web/dev-rig.sh start
//   cd apps/web && bun test src/lib/backend/live/rig-side-chat.test.ts
//
// It restarts engine b with HALTERIO_MOCK_QUESTION=1 and puts it back as it found it.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { sideChatConfig, sideChatRows, sideChatTarget } from "../../../ui/surfaces/side-chat/logic";
import type { ChatConfig } from "../../model/types";
import type { KeyValueStorage } from "../../protocol/ids";
import { staticTokenSource } from "../../protocol/token";
import type { ReadableStore } from "../../store";
import type { Backend, TranscriptState } from "../backend";
import { createLiveBackend } from "./index";

interface RigEngine {
  name: string;
  deviceId: string;
  spaceId: string;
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
const PACING = { HALTERIO_MOCK_DELAY_MS: process.env.HALTERIO_MOCK_DELAY_MS ?? "100", HALTERIO_MOCK_CHARS: process.env.HALTERIO_MOCK_CHARS ?? "24" };
const MOCK: ChatConfig = { harness: "mock", model: null, reasoning: null, modelOptions: {}, sandbox: "workspace-write" };

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function rigCommand(args: string[], env: Record<string, string> = {}): { ok: boolean; out: string } {
  const run = Bun.spawnSync(["bash", SCRIPT, ...args], { env: { ...process.env, ...PACING, ...env }, stdout: "pipe", stderr: "pipe" });
  return { ok: run.exitCode === 0, out: `${run.stdout.toString()}${run.stderr.toString()}` };
}

async function rigDo(args: string[], env: Record<string, string> = {}): Promise<boolean> {
  const result = rigCommand(args, env);
  if (!result.ok) console.log(result.out);
  await sleep(400);
  return result.ok;
}

async function loadRig(): Promise<Rig | undefined> {
  if (!existsSync(SCRIPT)) return undefined;
  const manifest = process.env.HALTERIO_RIG_MANIFEST ?? /HALTERIO_RIG_MANIFEST='([^']+)'/.exec(rigCommand(["env"]).out)?.[1];
  if (!manifest || !existsSync(manifest)) return undefined;
  const rig = JSON.parse(readFileSync(manifest, "utf8")) as Rig;
  if (!Array.isArray(rig.engines) || rig.engines.length < 2) return undefined;
  try {
    const health = await fetch(`${rig.edgeUrl}/health`, { signal: AbortSignal.timeout(2_000) });
    if (!health.ok) return undefined;
  } catch {
    return undefined;
  }
  return rig;
}

const rig = await loadRig();
if (!rig) console.log("rig-side-chat.test.ts: the rig is down (scripts/web/dev-rig.sh start); skipping");

function memoryStorage(): KeyValueStorage {
  const map = new Map<string, string>();
  return { getItem: (k) => map.get(k) ?? null, setItem: (k, v) => void map.set(k, v), removeItem: (k) => void map.delete(k) };
}

function backendFor(r: Rig): Backend {
  return createLiveBackend({
    tokens: staticTokenSource({ accessToken: r.token, edgeHttp: r.edgeUrl, edgeWs: r.edgeWsUrl, user: { id: r.userId, email: `${r.userId}@rig.test` }, org: { id: r.orgId, name: r.orgId } }),
    storage: memoryStorage(),
    isOnline: () => true,
  });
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
    const timer = setTimeout(() => finish(() => reject(new Error(`timed out waiting for ${what}`))), timeoutMs);
    check();
  });
}

const turnDone = (t: TranscriptState, after: number): boolean => {
  const last = t.entries[t.entries.length - 1];
  return t.phase === "ready" && t.entries.length >= after && last?.role === "assistant" && last.status !== "streaming" && t.pendingSends.length === 0;
};

describe.skipIf(!rig)("side chats on the rig", () => {
  const r = rig as Rig;
  const a = r?.engines[0] as RigEngine;
  const b = r?.engines[1] as RigEngine;
  let backend: Backend;
  let keep: (() => void)[] = [];

  beforeAll(() => {
    backend = backendFor(r);
    backend.start();
    keep.push(backend.workspace.subscribe(() => {}), backend.connection.subscribe(() => {}));
    backend.setHomeEngine(a.deviceId);
  });

  afterAll(() => {
    for (const un of keep) un();
    keep = [];
    backend?.dispose();
    const up = rigCommand(["start"]);
    if (!up.ok) console.log(up.out);
  });

  test("fork a session into a side chat, run a turn in it, and find it again after a reload", async () => {
    await until(backend.workspace, (w) => w.loaded && [a, b].every((e) => w.projects.some((p) => p.spaces.some((s) => s.id === e.spaceId))), 60_000, "the rig's projects");
    await until(backend.connection, (c) => c.home.status === "connected", 30_000, "the home engine");
    await until(backend.workspace, (w) => w.deviceById.get(b.deviceId)?.presence === "online", 90_000, "engine b online");
    const ask = `side chat rig ${Date.now()}: the parent to fork`;
    const created = await backend.createSession({ prompt: ask, config: MOCK, target: { kind: "project", spaceId: b.spaceId, checkout: { kind: "current" } } });
    const parentId = created.chatId;
    await until(backend.session(parentId).transcript, (t) => turnDone(t, 2), 90_000, "the parent's reply");
    const parent = (await until(backend.workspace, (w) => w.byId.get(parentId)?.chat.cwd !== undefined, 30_000, "the parent's folder")).byId.get(parentId)?.chat;
    if (!parent) throw new Error("no parent row");

    const forkId = crypto.randomUUID();
    const made = await backend.sideChat.fork({ sourceChatId: parentId, parentChatId: parentId, chatId: forkId });
    expect(made).toEqual({ chatId: forkId, deviceId: b.deviceId });
    // In the workspace at once, so its tab shows it.
    const row = backend.workspace.get().byId.get(forkId);
    expect(row?.chat).toMatchObject({ parentChatId: parentId, deviceId: b.deviceId, spaceId: parent.spaceId, cwd: parent.cwd });
    expect(row?.chat.config?.harness).toBe("mock");
    // Asking again with the same id (a reload mid-fork) gives the same side chat.
    expect(await backend.sideChat.fork({ sourceChatId: parentId, parentChatId: parentId, chatId: forkId })).toEqual({ chatId: forkId, deviceId: b.deviceId });

    const side = backend.session(forkId);
    const copied = await until(side.transcript, (t) => t.phase === "ready" && t.entries.some((e) => e.parts.some((p) => p.kind === "fork")), 60_000, "the fork's copied conversation");
    expect(copied.entries.find((e) => e.role === "user")?.parts.find((p) => p.kind === "text")).toMatchObject({ text: ask });
    expect(copied.entries.some((e) => e.role === "assistant" && e.status === "complete")).toBe(true);
    const before = copied.entries.length;
    await side.send({ text: "And in one line?" });
    await until(side.transcript, (t) => turnDone(t, before + 2), 90_000, "the fork's own turn");

    const again = backendFor(r);
    again.start();
    const keepAgain = [again.workspace.subscribe(() => {}), again.connection.subscribe(() => {})];
    try {
      const ws = await until(again.workspace, (w) => w.loaded && w.byId.has(forkId), 60_000, "the fork after a reload");
      expect(ws.byId.get(forkId)?.chat.parentChatId).toBe(parentId);
      expect(sideChatRows(ws, parentId).map((x) => x.view.id)).toEqual([forkId]);
      const read = await until(again.session(forkId).transcript, (t) => turnDone(t, before + 2), 60_000, "the fork's transcript after a reload");
      expect(read.entries.filter((e) => e.role === "user").map((e) => e.parts.find((p) => p.kind === "text"))).toMatchObject([{ text: ask }, { text: "And in one line?" }]);
    } finally {
      for (const un of keepAgain) un();
      again.dispose();
    }
    await backend.deleteSession(forkId);
    await backend.deleteSession(parentId);
  }, 300_000);

  test("start a side chat, answer its question, and find it again after a reload", async () => {
    await until(backend.workspace, (w) => w.loaded && [a, b].every((e) => w.projects.some((p) => p.spaces.some((s) => s.id === e.spaceId))), 60_000, "the rig's projects");
    await until(backend.connection, (c) => c.home.status === "connected", 30_000, "the home engine");
    // The parent: a session on engine b, one plain turn.
    await until(backend.workspace, (w) => w.deviceById.get(b.deviceId)?.presence === "online", 90_000, "engine b online");
    const created = await backend.createSession({ prompt: `side chat rig ${Date.now()}: the parent`, config: MOCK, target: { kind: "project", spaceId: b.spaceId, checkout: { kind: "current" } } });
    const parentId = created.chatId;
    await until(backend.session(parentId).transcript, (t) => turnDone(t, 2), 90_000, "the parent's reply");
    const parentRow = await until(backend.workspace, (w) => w.byId.get(parentId)?.chat.cwd !== undefined, 30_000, "the parent's folder");
    const parent = parentRow.byId.get(parentId)?.chat;
    if (!parent) throw new Error("no parent row");

    // The mock agent asks questions only engine-wide: restart engine b in that mode.
    expect(await rigDo(["stop-engine", "b"])).toBe(true);
    expect(await rigDo(["start"], { HALTERIO_MOCK_QUESTION: "1" })).toBe(true);
    try {
      await until(backend.workspace, (w) => w.deviceById.get(b.deviceId)?.presence === "online", 90_000, "engine b online again");
      const sideId = crypto.randomUUID();
      const made = await backend.createSession({
        prompt: "Which suites gate the merge?",
        config: sideChatConfig(parent, MOCK),
        target: sideChatTarget(parent),
        parentChatId: parentId,
        chatId: sideId,
      });
      expect(made).toEqual({ chatId: sideId, deviceId: b.deviceId });
      const side = backend.session(sideId);
      const question = await until(side.question, (q) => q !== null && !q.answering, 60_000, "the side chat's question");
      await until(backend.workspace, (w) => w.byId.get(sideId)?.indicator === "awaitingInput", 30_000, "the side chat to read Needs you");
      // The parent rolls it up as one that needs you.
      expect(backend.workspace.get().byId.get(parentId)?.sideChats).toMatchObject({ total: 1, needsYou: 1 });
      await side.respond(question?.requestId ?? "", (question?.part.questions ?? []).map((q) => ({ questionId: q.id, labels: [q.options[1] ?? q.options[0] ?? "Yes"] })));
      for (let i = 0; i < 6; i++) {
        const next = await until(side.question, (q) => (q !== null && !q.answering && q.requestId !== question?.requestId) || turnDone(side.transcript.get(), 2), 60_000, "the answer to be taken");
        if (next === null || turnDone(side.transcript.get(), 2)) break;
        await side.respond(next.requestId, next.part.questions.map((q) => ({ questionId: q.id, labels: [q.options[0] ?? "Yes"] })));
        await sleep(300);
      }
      const done = await until(side.transcript, (t) => turnDone(t, 2), 60_000, "the side chat's turn");
      expect(done.entries.some((e) => e.parts.some((p) => p.kind === "text" && p.text.includes("Locked in")))).toBe(true);

      // A reload: a fresh backend finds it under its parent, in the parent's folder.
      const again = backendFor(r);
      again.start();
      const keepAgain = [again.workspace.subscribe(() => {}), again.connection.subscribe(() => {})];
      try {
        const ws = await until(again.workspace, (w) => w.loaded && w.byId.has(sideId), 60_000, "the side chat after a reload");
        const row = ws.byId.get(sideId);
        expect(row?.chat.parentChatId).toBe(parentId);
        expect(row?.topLevel).toBe(false);
        expect(row?.deviceId).toBe(b.deviceId);
        expect(row?.chat.cwd).toBe(parent.cwd as string);
        expect(row?.chat.spaceId).toBe(parent.spaceId as string);
        expect(sideChatRows(ws, parentId).map((x) => x.view.id)).toEqual([sideId]);
        const read = await until(again.session(sideId).transcript, (t) => turnDone(t, 2), 60_000, "the side chat's transcript after a reload");
        expect(read.entries.filter((e) => e.role === "user").map((e) => e.parts.find((p) => p.kind === "text"))).toMatchObject([{ text: "Which suites gate the merge?" }]);
        expect(read.entries.some((e) => e.parts.some((p) => p.kind === "input" && p.resolved))).toBe(true);
      } finally {
        for (const un of keepAgain) un();
        again.dispose();
      }
      await backend.deleteSession(sideId);
      await backend.deleteSession(parentId);
    } finally {
      expect(await rigDo(["stop-engine", "b"])).toBe(true);
      expect(await rigDo(["start"], { HALTERIO_MOCK_QUESTION: "0" })).toBe(true);
    }
    await until(backend.workspace, (w) => w.deviceById.get(b.deviceId)?.presence === "online", 90_000, "engine b back in its usual mode");
  }, 600_000);
});
