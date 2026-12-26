// The LiveBackend against real engines: the local rig of scripts/web/dev-rig.sh (a local
// edge in dev auth and two headless engines on the mock agent). Skipped when the rig is
// down. The token source is the rig's dev bearer; everything else is the code the browser
// runs, over real WebSockets.
//
//   HALTERIO_MOCK_DELAY_MS=100 HALTERIO_MOCK_CHARS=24 scripts/web/dev-rig.sh start
//   cd apps/web && bun test src/lib/backend/live/rig.test.ts
//
// The tests stop and start engine b and the edge; they leave the rig running as they
// found it.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { ChatConfig, SessionMessageEntry } from "../../model/types";
import type { KeyValueStorage } from "../../protocol/ids";
import { splitAttachmentTrailer } from "../../model/view";
import { staticTokenSource } from "../../protocol/token";
import type { ReadableStore } from "../../store";
import { BackendError, type Backend, type SessionHandle, type TranscriptState } from "../backend";
import { createLiveBackend } from "./index";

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

const SCRIPT = resolve(dirname(fileURLToPath(import.meta.url)), "../../../../../../scripts/web/dev-rig.sh");
const PACING = { HALTERIO_MOCK_DELAY_MS: process.env.HALTERIO_MOCK_DELAY_MS ?? "100", HALTERIO_MOCK_CHARS: process.env.HALTERIO_MOCK_CHARS ?? "24" };

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function rigCommand(args: string[], env: Record<string, string> = {}): { ok: boolean; out: string } {
  const run = Bun.spawnSync(["bash", SCRIPT, ...args], { env: { ...process.env, ...PACING, ...env }, stdout: "pipe", stderr: "pipe" });
  return { ok: run.exitCode === 0, out: `${run.stdout.toString()}${run.stderr.toString()}` };
}

/** The command blocks this process while it runs: afterwards, let the sockets hear what happened. */
async function rigDo(args: string[], env: Record<string, string> = {}): Promise<boolean> {
  const result = rigCommand(args, env);
  if (!result.ok) console.log(result.out);
  await sleep(400);
  return result.ok;
}

async function loadRig(): Promise<Rig | undefined> {
  if (!existsSync(SCRIPT)) return undefined;
  let manifest = process.env.HALTERIO_RIG_MANIFEST;
  if (!manifest) manifest = /HALTERIO_RIG_MANIFEST='([^']+)'/.exec(rigCommand(["env"]).out)?.[1];
  if (!manifest || !existsSync(manifest)) return undefined;
  const rig = JSON.parse(readFileSync(manifest, "utf8")) as Rig;
  if (!Array.isArray(rig.engines) || rig.engines.length < 2) return undefined;
  try {
    const health = await fetch(`${rig.edgeUrl}/health`, { signal: AbortSignal.timeout(2_000) });
    if (!health.ok) return undefined;
    for (const engine of rig.engines) {
      const status = await fetch(`${rig.edgeUrl}/device/${engine.deviceId}/status`, { headers: { authorization: `Bearer ${rig.token}` }, signal: AbortSignal.timeout(2_000) });
      if (!status.ok || ((await status.json()) as { hostConnected?: boolean }).hostConnected !== true) return undefined;
    }
  } catch {
    return undefined;
  }
  return rig;
}

const rig = await loadRig();
if (!rig) console.log("rig.test.ts: the rig is down (scripts/web/dev-rig.sh start); skipping");

const MOCK: ChatConfig = { harness: "mock", model: null, reasoning: null, modelOptions: {}, sandbox: "workspace-write" };

function memoryStorage(): KeyValueStorage {
  const map = new Map<string, string>();
  return { getItem: (k) => map.get(k) ?? null, setItem: (k, v) => void map.set(k, v), removeItem: (k) => void map.delete(k) };
}

function backendFor(r: Rig, options: { directHostLinks?: boolean } = {}): Backend {
  return createLiveBackend({
    tokens: staticTokenSource({ accessToken: r.token, edgeHttp: r.edgeUrl, edgeWs: r.edgeWsUrl, user: { id: r.userId, email: `${r.userId}@rig.test` }, org: { id: r.orgId, name: r.orgId } }),
    storage: memoryStorage(),
    isOnline: () => true,
    ...options,
  });
}

/** Subscribe (which starts the store's work) and wait for a value. */
function until<T>(store: ReadableStore<T>, accept: (value: T) => boolean, timeoutMs: number, what: string): Promise<T> {
  return new Promise<T>((resolvePromise, reject) => {
    let done = false;
    const finish = (fn: () => void) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      clearInterval(poll);
      // Leave the subscription up for a moment: the next wait on the same store reuses its stream.
      setTimeout(unsubscribe, 50);
      fn();
    };
    const check = () => {
      const value = store.get();
      if (accept(value)) finish(() => resolvePromise(value));
    };
    const unsubscribe = store.subscribe(check);
    const poll = setInterval(check, 100);
    const timer = setTimeout(() => finish(() => reject(new Error(`timed out waiting for ${what}; last value: ${safe(store.get())}`))), timeoutMs);
    check();
  });
}

function safe(value: unknown): string {
  try {
    return JSON.stringify(value, (_k, v) => (v instanceof Map ? Object.fromEntries(v) : v instanceof Error ? v.message : v))?.slice(0, 1_500) ?? String(value);
  } catch {
    return String(value);
  }
}

const lastAssistant = (t: TranscriptState): SessionMessageEntry | undefined => [...t.entries].reverse().find((e) => e.role === "assistant");
const turnDone = (t: TranscriptState, after: number): boolean => {
  const last = t.entries[t.entries.length - 1];
  return t.phase === "ready" && t.entries.length >= after && last?.role === "assistant" && last.status !== "streaming" && t.pendingSends.length === 0;
};

async function newSession(backend: Backend, engine: RigEngine, prompt: string): Promise<SessionHandle> {
  await until(backend.workspace, (w) => w.loaded && w.projects.some((p) => p.spaces.some((s) => s.id === engine.spaceId)), 30_000, "the project");
  await until(backend.connection, (c) => c.home.status === "connected", 30_000, "the home engine");
  const created = await backend.createSession({ prompt, config: MOCK, target: { kind: "project", spaceId: engine.spaceId, checkout: { kind: "current" } } });
  expect(created.deviceId).toBe(engine.deviceId);
  return backend.session(created.chatId);
}

describe.skipIf(!rig)("LiveBackend on the rig", () => {
  const r = rig as Rig;
  const a = r?.engines[0] as RigEngine;
  const b = r?.engines[1] as RigEngine;
  let backend: Backend;
  let keep: (() => void)[] = [];
  /** The workspace is loaded and the home engine is connected. */
  let ready: Promise<void> = Promise.resolve();

  beforeAll(() => {
    backend = backendFor(r);
    backend.start();
    // React StrictMode mounts twice: start → dispose → start must end up running.
    backend.dispose();
    backend.start();
    keep.push(backend.workspace.subscribe(() => {}), backend.connection.subscribe(() => {}));
    backend.setHomeEngine(a.deviceId);
    ready = (async () => {
      await until(backend.workspace, (w) => w.loaded && [a, b].every((e) => w.projects.some((p) => p.spaces.some((s) => s.id === e.spaceId))), 30_000, "the rig's projects");
      await until(backend.connection, (c) => c.home.status === "connected", 30_000, "the home engine");
    })();
    ready.catch(() => undefined);
  });

  afterAll(() => {
    for (const un of keep) un();
    keep = [];
    backend?.dispose();
    // Whatever a failed test left stopped.
    const up = rigCommand(["start"]);
    if (!up.ok) console.log(up.out);
  });

  test("signs in from the token and shows the rig's computers, projects and sessions", async () => {
    const auth = await until(backend.auth, (s) => s.status === "signedIn", 10_000, "auth");
    expect(auth.status === "signedIn" && auth.org.id).toBe(r.orgId);
    const ws = await until(
      backend.workspace,
      (w) => w.loaded && w.deviceById.get(a.deviceId)?.presence === "online" && w.deviceById.get(b.deviceId)?.presence === "online",
      30_000,
      "both rig computers online",
    );
    expect(ws.devices.map((d) => d.name)).toEqual(expect.arrayContaining(["rig-a", "rig-b"]));
    expect(ws.devices.some((d) => d.id.startsWith("web-"))).toBe(false);
    const spaces = ws.projects.flatMap((p) => p.spaces.map((s) => s.id));
    expect(spaces).toEqual(expect.arrayContaining([a.spaceId, b.spaceId]));
    const connection = await until(backend.connection, (c) => c.registry === "connected" && c.home.status === "connected", 20_000, "registry and home engine");
    expect(connection.home.deviceId).toBe(a.deviceId);
    expect(connection.home.pinned).toBe(true);
    expect(connection.home.choices).toEqual(expect.arrayContaining([a.deviceId, b.deviceId]));
  }, 60_000);

  test("catalog: agents, models, folders and refs of a computer", async () => {
    const catalog = backend.catalog(a.deviceId);
    const agents = await until(catalog.agents, (l) => l.status === "ready", 20_000, "agents");
    expect(agents.data?.some((h) => h.id === "mock")).toBe(true);
    const models = await until(catalog.models("mock"), (l) => l.status === "ready" || l.status === "error", 30_000, "models");
    expect(models.data?.map((m) => m.id)).toContain("mock-1");
    const folders = await catalog.listFolders(dirname(a.project));
    expect(folders.entries.some((e) => e.name === "project" && e.isDir)).toBe(true);
    const refs = await catalog.listRefs(a.project);
    expect(refs.some((ref) => ref.current)).toBe(true);
    const failed = await catalog.listRefs("/no/such/repo").then(
      () => undefined,
      (e: unknown) => e,
    );
    expect(failed).toBeInstanceOf(BackendError);
    expect((failed as BackendError).message.startsWith("Couldn’t list branches")).toBe(true);
  }, 60_000);

  test("uploads a file that is not an image and reads it back, on the home engine and through it", async () => {
    const body = `# Notes\n${"line of notes\n".repeat(50_000)}`;
    for (const engine of [a, b]) {
      const { path } = await backend.uploadImage(engine.deviceId, new Blob([body], { type: "text/markdown" }), "notes.md");
      expect(path).toMatch(/[\\/]uploads[\\/][0-9a-zA-Z]{8}-notes\.md$/);
      const back = await backend.readAttachment(engine.deviceId, path);
      // Not a raster image, so it comes back as opaque bytes.
      expect(back.type).toBe("application/octet-stream");
      expect(await back.text()).toBe(body);
    }

    // Sent with a message: the engine takes it under the same trailer as an image.
    const session = await newSession(backend, a, `rig attach ${Date.now()}`);
    await until(session.transcript, (t) => turnDone(t, 2), 60_000, "the first reply");
    await until(session.activity, (x) => !x.busy, 20_000, "the session to go idle");
    await session.send({ text: "read the notes", images: [{ file: new Blob(["# Notes\n"], { type: "text/markdown" }), name: "notes.md" }] });
    const done = await until(session.transcript, (t) => turnDone(t, 4), 60_000, "the reply to the attachment");
    const sent = done.entries.filter((e) => e.role === "user").at(-1);
    const text = sent?.parts.map((p) => (p.kind === "text" ? p.text : "")).join("\n") ?? "";
    const split = splitAttachmentTrailer(text);
    expect(split.text).toBe("read the notes");
    expect(split.paths).toHaveLength(1);
    expect(split.paths[0]).toMatch(/[\\/]uploads[\\/][0-9a-zA-Z]{8}-notes\.md$/);
    expect(await (await backend.readAttachment(a.deviceId, split.paths[0] ?? "")).text()).toBe("# Notes\n");
  }, 180_000);

  test("creates a session on engine a and streams the mock agent's reply to completion", async () => {
    const prompt = `rig test ${Date.now()}: report in`;
    const session = await newSession(backend, a, prompt);
    // In the workspace as soon as the call resolved.
    expect(backend.workspace.get().byId.get(session.chatId)?.deviceId).toBe(a.deviceId);

    let frames = 0;
    let sawStreaming = false;
    const un = session.transcript.subscribe(() => {
      frames++;
      if (lastAssistant(session.transcript.get())?.status === "streaming") sawStreaming = true;
    });
    const done = await until(session.transcript, (t) => turnDone(t, 2), 60_000, "the reply to complete");
    un();
    const [user, assistant] = [done.entries[0], lastAssistant(done)];
    expect(user?.role).toBe("user");
    expect(user?.parts[0]).toMatchObject({ kind: "text", text: prompt });
    expect(assistant?.status).toBe("complete");
    expect(assistant?.parts.some((p) => p.kind === "text" && p.text.length > 40)).toBe(true);
    expect(assistant?.parts.some((p) => p.kind === "tool")).toBe(true);
    // The unpaced mock finishes a turn in about 100 ms, so the reply can be complete before
    // the first update arrives: whether a streaming state was seen is timing, not behaviour.
    // Streaming itself is checked on a paced rig (HALTERIO_MOCK_DELAY_MS, test-rig notes).
    void sawStreaming;
    expect(frames).toBeGreaterThanOrEqual(1);
    expect(done.hostPresence).toBe("online");
    expect(done.hostName).toBe("rig-a");

    const activity = await until(session.activity, (x) => !x.busy && x.lastCommand?.status === "applied", 20_000, "the session to go idle");
    expect(activity.lastCommand?.kind).toBe("run");
    expect(activity.sendBlocked).toBeUndefined();
    expect(activity.canQueue).toBe(true);
    expect(activity.canSteer).toBe(true);
    const view = await until(backend.workspace, (w) => w.byId.get(session.chatId)?.session?.lastTurnOutcome?.status === "completed", 20_000, "the row's outcome");
    expect(view.byId.get(session.chatId)?.projectName).toBe("rig-a");

    // A follow-up in the same session.
    await session.send({ text: "and once more" });
    expect(session.transcript.get().pendingSends.length + session.transcript.get().entries.filter((e) => e.role === "user").length).toBeGreaterThanOrEqual(2);
    const second = await until(session.transcript, (t) => turnDone(t, 4), 60_000, "the second reply");
    expect(second.entries.filter((e) => e.role === "user").length).toBe(2);

    // Changes: the checkout and its diff are the host's to answer.
    const checkout = await session.getCheckout();
    expect(checkout.path).toBe(a.project);
    const diff = await session.getDiff();
    expect(diff.cwd).toBe(a.project);
    expect(typeof diff.checksum).toBe("string");

    // Mutations through the home engine land in the registry.
    await backend.renameSession(session.chatId, "Renamed by the rig test");
    await until(backend.workspace, (w) => w.byId.get(session.chatId)?.title === "Renamed by the rig test", 15_000, "the new title");
    backend.markSeen(session.chatId);
    await until(backend.workspace, (w) => w.byId.get(session.chatId)?.unseen === false, 15_000, "seen");
    await backend.setSettled(session.chatId, true);
    await until(backend.workspace, (w) => w.byId.get(session.chatId)?.settled === true, 15_000, "settled");
  }, 180_000);

  test("a session on engine b is created, sent to and read through engine a as the home engine", async () => {
    const viaHome = backendFor(r, { directHostLinks: false });
    viaHome.start();
    const un = [viaHome.workspace.subscribe(() => {}), viaHome.connection.subscribe(() => {})];
    try {
      viaHome.setHomeEngine(a.deviceId);
      await until(viaHome.connection, (c) => c.home.deviceId === a.deviceId && c.home.status === "connected", 30_000, "home engine a");
      await until(viaHome.workspace, (w) => w.loaded && w.projects.some((p) => p.spaces.some((s) => s.id === b.spaceId)), 30_000, "engine b's project");
      const session = await newSession(viaHome, b, `rig test ${Date.now()}: through the home engine`);
      const done = await until(session.transcript, (t) => turnDone(t, 2), 90_000, "the reply through engine a");
      expect(lastAssistant(done)?.deviceId).toBe(b.deviceId);
      expect(done.hostName).toBe("rig-b");
      // Engine b was never dialed: everything went over engine a's link.
      expect([...viaHome.connection.get().links.keys()]).toEqual([a.deviceId]);
      // A call only the host can answer is forwarded with targetDeviceId.
      const checkout = await session.getCheckout();
      expect(checkout.path).toBe(b.project);
      const agents = await until(viaHome.catalog(b.deviceId).agents, (l) => l.status === "ready", 20_000, "engine b's agents through a");
      expect(agents.data?.some((h) => h.id === "mock")).toBe(true);
    } finally {
      for (const u of un) u();
      viaHome.dispose();
    }
  }, 180_000);

  test("host offline: presence changes, a send is queued, host-only calls are refused; it is delivered when the host returns", async () => {
    const session = await newSession(backend, b, `rig test ${Date.now()}: before going offline`);
    await until(session.transcript, (t) => turnDone(t, 2), 90_000, "the first reply on engine b");
    expect(session.transcript.get().hostPresence).toBe("online");

    expect(await rigDo(["stop-engine", "b"])).toBe(true);
    try {
      const offline = await until(session.transcript, (t) => t.hostPresence === "offline", 90_000, "engine b to read offline");
      expect(offline.hostOffline).toBe(true);
      expect(offline.phase).toBe("ready");
      expect(offline.entries.length).toBeGreaterThanOrEqual(2);
      expect(backend.workspace.get().deviceById.get(b.deviceId)?.presence).toBe("offline");

      // The home engine takes the command; it waits for the host.
      await session.send({ text: "sent while the host is offline" });
      const queued = await until(session.transcript, (t) => t.pendingSends.some((p) => p.state === "queued"), 15_000, "the send to read queued");
      expect(queued.entries[queued.entries.length - 1]?.role).toBe("user");
      expect(backend.workspace.get().byId.get(session.chatId)?.sendState).toBe("queued");
      const activity = session.activity.get();
      expect(activity.sendBlocked).toBeUndefined();
      expect(activity.lastCommand?.status).toBe("pending");

      for (const call of [() => session.stop(), () => session.getDiff(), () => session.removeQueued("nope")]) {
        const error = await call().then(
          () => undefined,
          (e: unknown) => e,
        );
        expect(error).toBeInstanceOf(BackendError);
        expect((error as BackendError).code).toBe("deviceOffline");
        expect((error as BackendError).message).toContain("rig-b is offline");
      }
    } finally {
      expect(await rigDo(["start"])).toBe(true);
    }

    await until(session.transcript, (t) => t.hostPresence === "online", 90_000, "engine b back online");
    const delivered = await until(session.transcript, (t) => turnDone(t, 4), 120_000, "the queued message to run");
    expect(delivered.entries.filter((e) => e.role === "user").length).toBe(2);
    expect(delivered.pendingSends).toEqual([]);
    await until(backend.workspace, (w) => w.byId.get(session.chatId)?.sendState === undefined, 15_000, "the queued mark to clear");
  }, 400_000);

  test("stops a running turn", async () => {
    // A turn long enough to stop: engine b repeats the mock agent's script.
    expect(await rigDo(["stop-engine", "b"])).toBe(true);
    expect(await rigDo(["start"], { HALTERIO_MOCK_REPEAT: "12" })).toBe(true);
    try {
      await until(backend.workspace, (w) => w.deviceById.get(b.deviceId)?.presence === "online", 90_000, "engine b online again");
      const session = await newSession(backend, b, `rig test ${Date.now()}: stop me`);
      await until(session.transcript, (t) => lastAssistant(t)?.status === "streaming" && (lastAssistant(t)?.parts.length ?? 0) > 0, 30_000, "the reply to start");
      const working = await until(session.activity, (x) => x.busy && x.turnStartedAt !== undefined, 15_000, "the row to read working");
      expect(working.stopping).toBe(false);
      await session.stop();
      expect(session.activity.get().lastCommand?.kind).toBe("interrupt");
      const stopped = await until(session.transcript, (t) => lastAssistant(t)?.status !== "streaming", 30_000, "the turn to end");
      expect(lastAssistant(stopped)?.status).toBe("aborted");
      const idle = await until(session.activity, (x) => !x.busy && !x.stopping && x.lastCommand?.status === "applied", 20_000, "idle after the stop");
      expect(idle.busy).toBe(false);
      const row = await until(backend.workspace, (w) => w.byId.get(session.chatId)?.session?.lastTurnOutcome !== undefined, 15_000, "the outcome");
      expect(row.byId.get(session.chatId)?.session?.lastTurnOutcome?.status).toBe("interrupted");
      await backend.deleteSession(session.chatId);
      await until(backend.workspace, (w) => !w.byId.has(session.chatId), 15_000, "the session to be gone");
    } finally {
      expect(await rigDo(["stop-engine", "b"])).toBe(true);
      expect(await rigDo(["start"])).toBe(true);
    }
    await until(backend.workspace, (w) => w.deviceById.get(b.deviceId)?.presence === "online", 90_000, "engine b back in its usual mode");
  }, 400_000);

  test("answers a question the agent asks", async () => {
    // The mock agent asks questions only engine-wide: restart engine b in that mode.
    expect(await rigDo(["stop-engine", "b"])).toBe(true);
    expect(await rigDo(["start"], { HALTERIO_MOCK_QUESTION: "1" })).toBe(true);
    try {
      await until(backend.workspace, (w) => w.deviceById.get(b.deviceId)?.presence === "online", 90_000, "engine b online again");
      const session = await newSession(backend, b, `rig test ${Date.now()}: ask me`);
      const question = await until(session.question, (q) => q !== null && !q.answering, 60_000, "a question");
      expect(question?.part.questions.length).toBeGreaterThan(0);
      await until(backend.workspace, (w) => w.byId.get(session.chatId)?.indicator === "awaitingInput", 20_000, "the row to read Needs you");
      const answers = (question?.part.questions ?? []).map((q) => ({ questionId: q.id, labels: [q.options[0] ?? "Yes"] }));
      await session.respond(question?.requestId ?? "", answers);
      expect(session.question.get()?.answering ?? true).toBe(true);
      // The mock may ask more than once: answer until the turn ends.
      for (let i = 0; i < 6; i++) {
        const next = await until(session.question, (q) => (q !== null && !q.answering && q.requestId !== question?.requestId) || turnDone(session.transcript.get(), 2), 60_000, "the answer to be taken");
        if (next === null || turnDone(session.transcript.get(), 2)) break;
        await session.respond(next.requestId, next.part.questions.map((q) => ({ questionId: q.id, labels: [q.options[0] ?? "Yes"] })));
        await sleep(300);
      }
      const done = await until(session.transcript, (t) => turnDone(t, 2), 60_000, "the turn after the answer");
      expect(done.entries.some((e) => e.parts.some((p) => p.kind === "input" && p.resolved))).toBe(true);
      expect(session.question.get()).toBeNull();
    } finally {
      expect(await rigDo(["stop-engine", "b"])).toBe(true);
      expect(await rigDo(["start"])).toBe(true);
    }
    await until(backend.workspace, (w) => w.deviceById.get(b.deviceId)?.presence === "online", 90_000, "engine b back in its usual mode");
  }, 400_000);

  test("reconnects after the edge restarts", async () => {
    const session = await newSession(backend, a, `rig test ${Date.now()}: before the edge restarts`);
    await until(session.transcript, (t) => turnDone(t, 2), 60_000, "the first reply");
    const keepTranscript = session.transcript.subscribe(() => {});
    try {
      expect(await rigDo(["stop-edge"])).toBe(true);
      const down = await until(backend.connection, (c) => c.registry === "reconnecting" && c.home.status !== "connected", 60_000, "the app to notice");
      expect(down.registry).toBe("reconnecting");
      // What was loaded stays on screen.
      expect(session.transcript.get().phase).toBe("ready");
      expect(session.transcript.get().entries.length).toBeGreaterThanOrEqual(2);
    } finally {
      expect(await rigDo(["start"])).toBe(true);
    }
    backend.reconnect();
    await until(backend.connection, (c) => c.registry === "connected" && c.home.status === "connected", 120_000, "the sockets to come back");
    await until(backend.workspace, (w) => w.deviceById.get(a.deviceId)?.presence === "online", 60_000, "engine a online");
    await session.send({ text: "after the edge came back" });
    const done = await until(session.transcript, (t) => turnDone(t, 4), 90_000, "a reply over the new sockets");
    expect(done.entries.filter((e) => e.role === "user").length).toBe(2);
    keepTranscript();
  }, 400_000);
});
