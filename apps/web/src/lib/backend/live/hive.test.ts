// The Hive over the LiveBackend, against a fake edge (the harness of live.test.ts, in
// brief): the rows the registry holds, the order a new bug's calls go out in, and the
// files its host answers.

import { describe, expect, test } from "bun:test";
import { isKickoff, type HiveBug } from "../../model/hive";
import { lookAroundAutomation } from "../../model/hive-schedule";
import type { ChatConfig } from "../../model/types";
import { decodeFrame, decodeText, KIND_ECHO, KIND_RPC } from "../../protocol/frame";
import type { KeyValueStorage } from "../../protocol/ids";
import type { RegistryRow } from "../../protocol/registry-replica";
import { FakeClock, FakeSocket, flush } from "../../protocol/testing";
import { staticTokenSource } from "../../protocol/token";
import type { Backend } from "../backend";
import { overlayHive } from "./core";
import { createLiveBackend } from "./index";

const T0 = 1_800_000_000_000;
const CAPS = ["hive-outcomes-v1", "composer-references-v1", "message-queue-v1", "message-queue-actions-v1", "message-queue-attachments-v1", "projectless-scratch-v1"];
const MOCK: ChatConfig = { harness: "mock", model: null, reasoning: null, modelOptions: {}, sandbox: "workspace-write" };

function row(kind: string, id: string, fields: Record<string, unknown>): RegistryRow {
  return { kind, id, seq: 1, deleted: false, fields: fields as RegistryRow["fields"], clocks: Object.fromEntries(Object.keys(fields).map((k) => [k, `${String(T0 - 5_000).padStart(13, "0")}-000000-host`])) };
}

interface Call {
  method: string;
  params: Record<string, unknown>;
}

/** One desktop ("mac") online, its project and three sessions; the registry's hive rows. */
function edge(hiveRows: RegistryRow[], caps: readonly string[] = CAPS) {
  const clock = new FakeClock(T0);
  const calls: Call[] = [];
  const answers: Record<string, (params: Record<string, unknown>) => unknown> = {
    ListHarnesses: () => [{ id: "mock", name: "Mock", installed: true, enabled: true, reasoningLevels: [] }],
    CloudComputers: () => ({ computers: [], limit: 0, machines: [], available: false }),
    Mutate: () => ({ ok: true }),
    QueueCommand: () => ({ commandId: "cmd-1" }),
    GetCommandStatus: () => ({ status: "pending", resolution: null }),
    HiveFiles: (p) => (p.file === undefined ? { home: "/data/hive/lead", files: [{ name: "RULES.md", bytes: 9, modifiedMs: T0, preview: "# Rules\n- one" }] } : { name: p.file, content: "# Rules\n- one\n" }),
  };
  const streams: Record<string, unknown> = { WatchDevices: [{ id: "mac", name: "Studio", platform: "macos", capabilities: caps, lastSeenAt: new Date(T0).toISOString() }], WatchChats: [], WatchSessions: [], WatchSpaces: [] };
  const chat = (id: string, extra: Record<string, unknown> = {}) => row("chats", id, { id, deviceId: "mac", archived: false, cwd: "/work/app", spaceId: "sp1", config: MOCK, createdAt: T0 - 7e6, lastMessageAt: T0 - 6e6, lastSeenAt: T0, title: `Session ${id}`, ...extra });
  const rows = [
    row("devices", "mac", { id: "mac", name: "Studio", platform: "macos", capabilities: caps, createdAt: T0 - 9e6, lastSeenAt: T0 - 9e6, version: "0.5.0" }),
    row("spaces", "sp1", { id: "sp1", deviceId: "mac", path: "/work/app", gitDetected: true, createdAt: T0 - 8e6 }),
    chat("lead"),
    chat("plain"),
    chat("side", { parentChatId: "lead" }),
    ...hiveRows,
  ];
  const create = (url: string): FakeSocket => {
    const socket = new FakeSocket(url);
    if (url.includes("/registry/")) {
      socket.onSend = (data) => {
        if (typeof data !== "string" || data === "ping") return;
        const frame = JSON.parse(data) as Record<string, unknown>;
        if (frame.t === "hello") socket.json({ t: "state", seq: 10, full: true, gcFloor: 0, rows, presence: { mac: T0 - 1000 } });
      };
    } else {
      socket.onSend = (data) => {
        if (typeof data === "string") return;
        const frame = decodeFrame(data);
        if (frame.header.k === KIND_ECHO) return socket.echo();
        if (frame.header.k !== KIND_RPC) return;
        for (const line of decodeText(frame.payload).split("\n")) {
          if (!line.trim()) continue;
          const env = JSON.parse(line) as { id: number; method?: string; params?: Record<string, unknown> };
          if (!env.method) continue;
          const method = env.method;
          calls.push({ method, params: env.params ?? {} });
          queueMicrotask(() => {
            if (method in streams) return socket.rpc({ id: env.id, item: streams[method] });
            try {
              socket.rpc({ id: env.id, ok: answers[method]?.(env.params ?? {}) ?? { ok: true } });
            } catch (error) {
              socket.rpc({ id: env.id, err: (error as Error).message });
            }
          });
        }
      };
    }
    void Promise.resolve().then(() => socket.open());
    return socket;
  };
  return { clock, calls, answers, create, run: async (ms = 50) => { await clock.advance(ms); await flush(); } };
}

function memoryStorage(): KeyValueStorage {
  const map = new Map<string, string>();
  return { getItem: (k) => map.get(k) ?? null, setItem: (k, v) => void map.set(k, v), removeItem: (k) => void map.delete(k) };
}

function boot(e: ReturnType<typeof edge>): Backend {
  const backend = createLiveBackend({
    tokens: staticTokenSource({ accessToken: "user@org", edgeHttp: "http://edge", edgeWs: "ws://edge", user: { id: "user", email: "u@example.com" }, org: { id: "org", name: "Org" } }),
    createSocket: e.create,
    clock: e.clock,
    storage: memoryStorage(),
    isOnline: () => true,
    deviceStatus: async () => "connected",
  });
  backend.start();
  backend.workspace.subscribe(() => {});
  return backend;
}

const hiveRow = (chatId: string, fields: Record<string, unknown>) => row("preferences", `hive:${chatId}`, { member: true, species: "bee", spaceIds: [], githubRepos: [], createdAt: "2027-01-15T08:00:00Z", ...fields });

describe("LiveBackend: the Hive", () => {
  test("reads hive rows: members whose session it knows, top-level only, an unknown face as the ant", async () => {
    const e = edge([
      hiveRow("lead", { species: "cicada", spaceIds: ["sp9"] }),
      hiveRow("side", {}),
      hiveRow("on-a-peer", {}),
      hiveRow("plain", { member: false }),
    ]);
    const backend = boot(e);
    await e.run(100);
    const ws = backend.workspace.get();
    expect(ws.hive).toEqual([{ sessionId: "lead", species: "ant", spaceIds: ["sp9"], githubRepos: [], createdAt: Date.parse("2027-01-15T08:00:00Z") }]);
    expect(ws.byId.get("lead")?.bug?.species).toBe("ant");
    backend.dispose();
  });

  test("a new bug: createChat, its name, its row, then the kickoff as its first run", async () => {
    const e = edge([]);
    const backend = boot(e);
    await e.run(100);
    const made = await backend.hive.create({ name: "Checkout", species: "moth", spaceIds: ["sp1", "sp2"], githubRepos: ["me/api", "bad name"], target: { kind: "project", spaceId: "sp1", checkout: { kind: "current" } }, config: MOCK });
    const sent = e.calls.filter((c) => c.method === "Mutate" || c.method === "QueueCommand").map((c) => (c.method === "Mutate" ? (c.params.op as string) : c.method));
    expect(sent).toEqual(["createChat", "renameChat", "setHiveBug", "QueueCommand"]);
    const mutate = (op: string) => e.calls.find((c) => c.method === "Mutate" && c.params.op === op)?.params;
    expect(mutate("renameChat")).toEqual({ op: "renameChat", chatId: made.chatId, title: "Checkout" });
    // The row as the registry keeps it: not its own project, `owner/name` only.
    expect(mutate("setHiveBug")).toEqual({ op: "setHiveBug", chatId: made.chatId, species: "moth", spaceIds: ["sp2"], githubRepos: ["me/api"] });
    const run = e.calls.find((c) => c.method === "QueueCommand")?.params as { command: { request: { prompt: string } } };
    expect(isKickoff(run.command.request.prompt)).toBe(true);
    expect(run.command.request.prompt).toContain("Checkout, a lead in the Hive");
    // In the Hive at once, before the row comes back.
    expect(backend.workspace.get().hive.map((b) => b.sessionId)).toEqual([made.chatId]);
    backend.dispose();
  });

  test("a bug whose row can't be written is undone and says so; a bug starts in a project", async () => {
    const e = edge([]);
    const backend = boot(e);
    await e.run(100);
    e.answers.Mutate = (p) => {
      if (p.op === "setHiveBug") throw new Error("The registry is read-only right now.");
      return { ok: true };
    };
    const error = await backend.hive
      .create({ name: "Doomed", species: "ant", spaceIds: [], githubRepos: [], target: { kind: "project", spaceId: "sp1", checkout: { kind: "current" } }, config: MOCK, chatId: "doomed" })
      .then(() => undefined, (err: Error) => err);
    expect(error?.message).toBe("Couldn’t add it to the Hive. The registry is read-only right now.");
    await e.run(10);
    expect(e.calls.filter((c) => c.method === "Mutate").map((c) => c.params.op)).toEqual(["createChat", "renameChat", "setHiveBug", "deleteChat"]);
    expect(e.calls.some((c) => c.method === "QueueCommand")).toBe(false);
    expect(backend.workspace.get().byId.has("doomed")).toBe(false);
    expect(backend.workspace.get().hive).toEqual([]);

    const none = await backend.hive
      .create({ name: "x", species: "ant", spaceIds: [], githubRepos: [], target: { kind: "none", deviceId: "mac" }, config: MOCK })
      .then(() => undefined, (err: Error) => err);
    expect(none?.message).toBe("Couldn’t create the bug. A bug starts in a project.");
    backend.dispose();
  });

  test("edit and take out go to the home engine; files come from the bug's host", async () => {
    const e = edge([hiveRow("lead", {})]);
    const backend = boot(e);
    await e.run(100);
    await backend.hive.set("lead", { species: "spider", spaceIds: ["sp1", "sp3"], githubRepos: [] });
    expect(e.calls.filter((c) => c.method === "Mutate").at(-1)?.params).toEqual({ op: "setHiveBug", chatId: "lead", species: "spider", spaceIds: ["sp3"], githubRepos: [] });
    expect(backend.workspace.get().hive[0]?.species).toBe("spider");
    await backend.hive.remove("lead");
    expect(e.calls.filter((c) => c.method === "Mutate").at(-1)?.params).toEqual({ op: "removeHiveBug", chatId: "lead" });
    expect(backend.workspace.get().hive).toEqual([]);

    const files = backend.hive.files("lead");
    const stop = files.subscribe(() => {});
    await e.run(50);
    expect(files.get()).toMatchObject({ status: "ready", data: { home: "/data/hive/lead", files: [{ name: "RULES.md" }] } });
    expect(e.calls.find((c) => c.method === "HiveFiles")?.params).toEqual({ chatId: "lead" });
    // Read again a few seconds later, while it shows.
    const before = e.calls.filter((c) => c.method === "HiveFiles").length;
    await e.run(4_100);
    expect(e.calls.filter((c) => c.method === "HiveFiles").length).toBe(before + 1);
    stop();
    expect(await backend.hive.readFile("lead", "RULES.md")).toBe("# Rules\n- one\n");
    backend.dispose();
  });
});

describe("LiveBackend: the Hive catches up with the desktop", () => {
  const mutates = (e: ReturnType<typeof edge>) => e.calls.filter((c) => c.method === "Mutate").map((c) => c.params);

  test("a row's needs, purpose, pause and pull request news are read", async () => {
    const e = edge([hiveRow("lead", { needs: ["- Pick one [A | B]", "none"], needsAt: "2027-01-15T09:00:00Z", purpose: "Keep it green", paused: true, held: 2, pullRequestNews: false })]);
    const backend = boot(e);
    await e.run(100);
    expect(backend.workspace.get().hive[0]).toMatchObject({ needs: ["Pick one [A | B]"], needsAt: Date.parse("2027-01-15T09:00:00Z"), purpose: "Keep it green", paused: true, held: 2, pullRequestNews: false });
    backend.dispose();
  });

  test("a new bug with a purpose: its row carries it and its kickoff says it", async () => {
    const e = edge([]);
    const backend = boot(e);
    await e.run(100);
    const made = await backend.hive.create({ name: "Checkout", species: "moth", spaceIds: [], githubRepos: [], purpose: "  “Keep\nit green” ", target: { kind: "project", spaceId: "sp1", checkout: { kind: "current" } }, config: MOCK });
    expect(mutates(e).find((m) => m.op === "setHiveBug")).toEqual({ op: "setHiveBug", chatId: made.chatId, species: "moth", spaceIds: [], githubRepos: [], purpose: "Keep it green" });
    const run = e.calls.find((c) => c.method === "QueueCommand")?.params as { command: { request: { prompt: string } } };
    expect(run.command.request.prompt).toContain("The person said what you are for: “Keep it green”.");
    expect(isKickoff(run.command.request.prompt)).toBe(true);
    expect(backend.workspace.get().hive[0]?.purpose).toBe("Keep it green");
    backend.dispose();
  });

  test("a new bug from a template sends template and templateTz and the template's kickoff (H7)", async () => {
    const e = edge([]);
    const backend = boot(e);
    await e.run(100);
    const made = await backend.hive.create({ name: "Reviewer", species: "bee", spaceIds: [], githubRepos: [], template: "pull-request-review", target: { kind: "project", spaceId: "sp1", checkout: { kind: "current" } }, config: MOCK });
    const row = mutates(e).find((m) => m.op === "setHiveBug");
    expect(row).toMatchObject({ op: "setHiveBug", chatId: made.chatId, template: "pull-request-review" });
    expect(typeof row?.templateTz).toBe("string");
    expect(row?.templateTz).toBe(Intl.DateTimeFormat().resolvedOptions().timeZone);
    const run = e.calls.find((c) => c.method === "QueueCommand")?.params as { command: { request: { prompt: string } } };
    expect(isKickoff(run.command.request.prompt)).toBe(true);
    expect(run.command.request.prompt).toContain("Reviewer, a lead in the Hive, from the “Pull request review” template");
    // An edit never sends it; a template this build doesn't know is a plain bug.
    await backend.hive.set(made.chatId, { species: "bee", spaceIds: [], githubRepos: [] });
    expect(mutates(e).at(-1)).not.toHaveProperty("template");
    const plain = await backend.hive.create({ name: "Plain", species: "ant", spaceIds: [], githubRepos: [], template: "from-a-newer-app", target: { kind: "project", spaceId: "sp1", checkout: { kind: "current" } }, config: MOCK });
    expect(mutates(e).find((m) => m.op === "setHiveBug" && m.chatId === plain.chatId)).not.toHaveProperty("template");
    backend.dispose();
  });

  test("an edit sends the purpose only when asked to, and keeps what only the host writes", async () => {
    const e = edge([hiveRow("lead", { needs: ["Pick one"], needsAt: "2027-01-15T09:00:00Z", purpose: "Old", paused: true, held: 1 })]);
    const backend = boot(e);
    await e.run(100);
    await backend.hive.set("lead", { species: "spider", spaceIds: [], githubRepos: [] });
    expect(mutates(e).at(-1)).toEqual({ op: "setHiveBug", chatId: "lead", species: "spider", spaceIds: [], githubRepos: [] });
    // Shown at once, with its needs and pause as they were.
    expect(backend.workspace.get().hive[0]).toMatchObject({ species: "spider", purpose: "Old", needs: ["Pick one"], paused: true, held: 1 });
    await backend.hive.set("lead", { species: "spider", spaceIds: [], githubRepos: [], purpose: "" });
    expect(mutates(e).at(-1)).toMatchObject({ op: "setHiveBug", purpose: "" });
    expect(backend.workspace.get().hive[0]?.purpose).toBeUndefined();
    expect(backend.workspace.get().hive[0]?.needs).toEqual(["Pick one"]);
    backend.dispose();
  });

  test("pause, pull request news, adopt and release are their ops on the home engine; not shown before they take", async () => {
    const e = edge([hiveRow("lead", {}), hiveRow("plain", {})]);
    const backend = boot(e);
    await e.run(100);
    await backend.hive.setPaused("lead", true);
    await backend.hive.setPullRequestNews("lead", false);
    await backend.hive.adopt("plain", "lead");
    await backend.hive.release("side");
    expect(mutates(e)).toEqual([
      { op: "setHivePaused", chatId: "lead", paused: true },
      { op: "setHivePullRequestNews", chatId: "lead", on: false },
      { op: "adoptIntoCrew", chatId: "plain", bugChatId: "lead" },
      { op: "releaseFromCrew", chatId: "side" },
    ]);
    // The row changes when the registry says so (the host may refuse).
    expect(backend.workspace.get().hive.find((b) => b.sessionId === "lead")?.paused).toBeUndefined();
    backend.dispose();
  });

  test("Pause the Hive sends one op per bug whose state differs, all of them, and says the first failure", async () => {
    const e = edge([hiveRow("lead", {}), hiveRow("plain", { paused: true })]);
    const backend = boot(e);
    await e.run(100);
    e.answers.Mutate = (p) => {
      if (p.chatId === "lead") throw new Error("Studio can’t be reached right now.");
      return { ok: true };
    };
    const error = await backend.hive.pauseAll(["lead", "plain"], true).then(
      () => undefined,
      (err: Error) => err,
    );
    expect(mutates(e)).toEqual([{ op: "setHivePaused", chatId: "lead", paused: true }]);
    expect(error?.message).toBe("Couldn’t pause the Hive. Studio can’t be reached right now.");
    e.answers.Mutate = () => ({ ok: true });
    await backend.hive.pauseAll(["lead", "plain"], false);
    expect(mutates(e).at(-1)).toEqual({ op: "setHivePaused", chatId: "plain", paused: false });
    backend.dispose();
  });

  test("an engine older than the op says it needs an update", async () => {
    const e = edge([hiveRow("lead", {})]);
    const backend = boot(e);
    await e.run(100);
    e.answers.Mutate = () => {
      throw new Error("invalid params: unknown variant `setHivePaused`, expected one of `createChat`, `renameChat`");
    };
    const error = await backend.hive.setPaused("lead", true).then(
      () => undefined,
      (err: Error) => err,
    );
    expect(error?.message).toBe("Couldn’t pause the bug. Studio runs Halterio 0.5.0, which needs an update.");
    backend.dispose();
  });
});

describe("overlayHive", () => {
  const bug = (id: string, species: "ant" | "bee", at = 1) => ({ sessionId: id, species, spaceIds: [], githubRepos: [], createdAt: at });
  test("this tab's writes show until the registry says the same, then are forgotten", () => {
    const local = new Map<string, ReturnType<typeof bug> | null>([["a", bug("a", "bee", 99)], ["b", null]]);
    const rows = [bug("a", "ant", 5), bug("b", "ant")];
    // An edit keeps the day the bug joined; a removal hides it.
    expect(overlayHive(rows, local)).toEqual([{ ...bug("a", "bee"), createdAt: 5 }]);
    expect(local.size).toBe(2);
    expect(overlayHive([bug("a", "bee", 5)], local)).toEqual([bug("a", "bee", 5)]);
    expect(local.size).toBe(0);
  });

  test("a write shows its face, projects and purpose over the row, and keeps the row's needs and pause", () => {
    const have = { ...bug("a", "ant", 5), needs: ["Pick one"], needsAt: 9, paused: true, held: 2, purpose: "Old" };
    const local = new Map<string, HiveBug | null>([["a", { ...bug("a", "bee", 99), purpose: "New" }]]);
    expect(overlayHive([have], local)).toEqual([{ ...have, species: "bee", purpose: "New" }]);
    // The face landed but not the purpose: still shown.
    expect(overlayHive([{ ...have, species: "bee" }], local)[0]?.purpose).toBe("New");
    expect(local.size).toBe(1);
    expect(overlayHive([{ ...have, species: "bee", purpose: "New" }], local)).toEqual([{ ...have, species: "bee", purpose: "New" }]);
    expect(local.size).toBe(0);
  });

  test("once the write returned, the face and projects say it landed: an engine that dropped the purpose doesn't pin the overlay", () => {
    const have = { ...bug("a", "ant", 5), purpose: "Old" };
    const want: HiveBug = { ...bug("a", "bee", 99), purpose: "Keep it green" };
    const local = new Map<string, HiveBug | null>([["a", want]]);
    const returned = new WeakSet<HiveBug>();
    // Before the reply, the purpose still counts.
    expect(overlayHive([{ ...have, species: "bee" }], local, returned)[0]?.purpose).toBe("Keep it green");
    expect(local.size).toBe(1);
    returned.add(want);
    // The row says bee, no new purpose (v0.8.0 drops it): forgotten, and the row stands.
    expect(overlayHive([{ ...have, species: "bee" }], local, returned)).toEqual([{ ...have, species: "bee" }]);
    expect(local.size).toBe(0);
    // Another device then changes the face: it shows.
    expect(overlayHive([{ ...have, species: "moth" as never }], local, returned)[0]?.species).toBe("moth");
  });
});

describe("LiveBackend: RULES.md and CREW.md edited by hand", () => {
  test("WriteHiveFile goes to the bug's host with the text and its base; any other file is refused before a call", async () => {
    const e = edge([hiveRow("lead", {})]);
    e.answers.WriteHiveFile = (p) => ({ name: p.file, bytes: 12, modifiedMs: T0 + 5, preview: "# Rules\\n- two" });
    const backend = boot(e);
    await e.run(100);
    const saved = await backend.hive.writeFile("lead", "RULES.md", "# Rules\\n- two", "# Rules\\n- one\\n");
    expect(e.calls.find((c) => c.method === "WriteHiveFile")?.params).toEqual({ chatId: "lead", file: "RULES.md", content: "# Rules\\n- two", base: "# Rules\\n- one\\n" });
    expect(saved).toEqual({ name: "RULES.md", bytes: 12, modifiedMs: T0 + 5, preview: "# Rules\\n- two" });
    const refused = await backend.hive.writeFile("lead", "NOTES.md", "x", "").then(() => undefined, (err: Error) => err);
    expect(refused?.message).toBe("Couldn’t save the rules. Only RULES.md and CREW.md can be edited here.");
    expect(e.calls.filter((c) => c.method === "WriteHiveFile")).toHaveLength(1);
    // The host's refusal is its sentence.
    e.answers.WriteHiveFile = () => {
      throw new Error("It changed since you opened it. Load the new version, then make your edit again.");
    };
    const conflict = await backend.hive.writeFile("lead", "CREW.md", "x", "y").then(() => undefined, (err: Error) => err);
    expect(conflict?.message).toBe("Couldn’t save the rules. It changed since you opened it. Load the new version, then make your edit again.");
    backend.dispose();
  });
});

describe("LiveBackend: a bug's Schedule (H8)", () => {
  test("ListAutomations goes to the bug's host; the switch is SetAutomationEnabled there, and the host is read again", async () => {
    const e = edge([hiveRow("lead", {})]);
    let enabled = true;
    e.answers.ListAutomations = () => ({ automations: [{ automation: { id: "t1", name: "Morning", enabled, projectId: "sp1", triggers: [{ kind: "manual", webhook: { hookId: "whk_1" } }], action: { kind: "message_chat", chat: "lead", harness: "mock", prompt: "" } } }], pending: [], webhooks: true });
    e.answers.SetAutomationEnabled = (p) => {
      enabled = p.enabled === true;
      return { ok: true };
    };
    const backend = boot(e);
    await e.run(100);
    const timers = backend.hive.timers("lead");
    const stop = timers.subscribe(() => {});
    await e.run(50);
    expect(e.calls.find((c) => c.method === "ListAutomations")?.params).toEqual({});
    expect(timers.get().data?.automations.map((a) => [a.id, a.enabled])).toEqual([["t1", true]]);
    expect(timers.get().data?.webhooks).toBe(true);
    await backend.hive.setTimerEnabled("lead", "t1", false);
    expect(e.calls.find((c) => c.method === "SetAutomationEnabled")?.params).toEqual({ id: "t1", enabled: false });
    expect(timers.get().data?.automations[0]?.enabled).toBe(false);
    // Every 30 s while shown, not sooner.
    const before = e.calls.filter((c) => c.method === "ListAutomations").length;
    await e.run(10_000);
    expect(e.calls.filter((c) => c.method === "ListAutomations").length).toBe(before);
    await e.run(21_000);
    expect(e.calls.filter((c) => c.method === "ListAutomations").length).toBe(before + 1);
    stop();
    backend.dispose();
  });
});

describe("LiveBackend: upkeep (H14)", () => {
  test("the tidy switch is its op on the home engine; look around saves one timer on the host and hides the item", async () => {
    const e = edge([hiveRow("lead", { tidyNotes: true })]);
    // The host keeps what is saved.
    const kept: Record<string, unknown>[] = [];
    e.answers.ListAutomations = () => ({ automations: kept.map((automation) => ({ automation })), pending: [] });
    e.answers.SaveAutomation = (p) => {
      const saved = { ...(p.automation as Record<string, unknown>), id: "look-1" };
      kept.push(saved);
      return saved;
    };
    const backend = boot(e);
    await e.run(100);
    expect(backend.workspace.get().hive[0]?.tidyNotes).toBe(true);
    await backend.hive.setTidyNotes("lead", false);
    expect(e.calls.filter((c) => c.method === "Mutate").at(-1)?.params).toEqual({ op: "setHiveTidyNotes", chatId: "lead", on: false });
    const timers = backend.hive.timers("lead");
    const stop = timers.subscribe(() => {});
    await e.run(50);
    await backend.hive.addLookAround("lead");
    const save = e.calls.find((c) => c.method === "SaveAutomation")?.params as { automation: Record<string, unknown>; confirmFullAccess: boolean };
    expect(save.confirmFullAccess).toBe(false);
    expect(save.automation).toMatchObject({ name: "Session lead: look around", enabled: true, projectId: "sp1", preflight: { kind: "no_new_commits" }, policy: { maxRunsPerHour: 1 }, triggers: [{ kind: "schedule", preset: "weekdays", time: "09:00" }], action: { kind: "message_chat", chat: "lead", harness: "mock" } });
    expect(String((save.automation.action as { prompt: string }).prompt).startsWith("[Look around] Start one crew session")).toBe(true);
    expect(timers.get().data?.automations.map((a) => a.id)).toEqual(["look-1"]);
    // A second click saves nothing more.
    await backend.hive.addLookAround("lead");
    expect(e.calls.filter((c) => c.method === "SaveAutomation")).toHaveLength(1);
    stop();
    backend.dispose();
  });

  test("look around reads the host's timers again first: one added elsewhere since is not saved twice", async () => {
    const e = edge([hiveRow("lead", {})]);
    e.answers.ListAutomations = () => ({ automations: [], pending: [] });
    e.answers.SaveAutomation = (p) => ({ ...(p.automation as Record<string, unknown>), id: "look-1" });
    const backend = boot(e);
    await e.run(100);
    const timers = backend.hive.timers("lead");
    const stop = timers.subscribe(() => {});
    await e.run(50);
    stop();
    expect(timers.get().data?.automations).toEqual([]);
    // Another tab adds it; this tab's snapshot still has none.
    const elsewhere = { ...lookAroundAutomation("Session lead", "lead", "sp1", "mock", "UTC", new Date(T0).toISOString()), id: "look-other" };
    e.answers.ListAutomations = () => ({ automations: [{ automation: elsewhere }], pending: [] });
    const reads = e.calls.filter((c) => c.method === "ListAutomations").length;
    await backend.hive.addLookAround("lead");
    expect(e.calls.filter((c) => c.method === "ListAutomations").length).toBe(reads + 1);
    expect(e.calls.filter((c) => c.method === "SaveAutomation")).toHaveLength(0);
    expect(timers.get().data?.automations.map((a) => a.id)).toEqual(["look-other"]);
    backend.dispose();
  });
});

describe("LiveBackend: conversations (H13)", () => {
  test("a session that is a bug itself is no conversation, whatever its hive-thread row says", async () => {
    const e = edge([hiveRow("lead", {}), hiveRow("former", {}), row("preferences", "hive-thread:former", { bugId: "lead", createdAt: "2027-01-15T09:00:00Z" })]);
    const backend = boot(e);
    await e.run(100);
    expect(backend.workspace.get().hiveThreads).toEqual([]);
    backend.dispose();
  });

  test("hive-thread rows are read; New conversation is createChat in the bug's place, then setHiveThread to its host", async () => {
    const e = edge([hiveRow("lead", {}), row("preferences", "hive-thread:plain", { bugId: "lead", createdAt: "2027-01-15T09:00:00Z" }), row("preferences", "hive-thread:bad id", { bugId: "lead", createdAt: "2027-01-15T09:00:00Z" })]);
    const backend = boot(e);
    await e.run(100);
    expect(backend.workspace.get().hiveThreads.map((t) => t.sessionId)).toEqual(["plain"]);
    const id = await backend.hive.newConversation("lead");
    const ops = e.calls.filter((c) => c.method === "Mutate").map((c) => c.params);
    expect(ops[0]).toEqual({ op: "createChat", chatId: id, spaceId: "sp1", cwd: "/work/app", config: MOCK });
    expect(ops[1]).toEqual({ op: "setHiveThread", chatId: id, bugChatId: "lead", targetDeviceId: "mac" });
    // A refusal deletes the session again and says the host's sentence.
    e.answers.Mutate = (p) => {
      if (p.op === "setHiveThread") throw new Error("“Checkout” is a bug in the Hive.");
      return { ok: true };
    };
    const err = await backend.hive.newConversation("lead").then(() => undefined, (x: Error) => x);
    expect(err?.message).toContain("Couldn’t start the conversation");
    await e.run(10);
    expect(e.calls.filter((c) => c.method === "Mutate").at(-1)?.params.op).toBe("deleteChat");
    backend.dispose();
  });
});

describe("LiveBackend: put off, templates of your own, outcomes (H18 to H20)", () => {
  const outcome = { id: "o1", title: "Flaky failures a week", better: "lower", status: "proposed", command: "gh run list | count", every: "day", timeoutSecs: 180, proposedAt: "2027-01-15T08:00:00Z", points: [], turnsUsed: 0, extraTurns: 0, measuring: false, failures: 0 };
  const COMMAND = "gh run list --limit 200 \\\n  | python scripts/flaky.py --days 7 --count  ";

  test("put off, let go and bring back are snoozeHiveNeed on the home engine, shown at once and undone when refused", async () => {
    const e = edge([hiveRow("lead", { needs: ["Pick Stripe or Adyen [Stripe | Adyen]", "Name it"], needsAt: "2027-01-15T08:00:00Z" })]);
    const backend = boot(e);
    await e.run(100);
    const snoozed = () => backend.workspace.get().hive[0]?.snoozed;
    const ops = () => e.calls.filter((c) => c.method === "Mutate").map((c) => c.params);
    const until = T0 + 3_600_000;
    const put = backend.hive.putOff("lead", "Pick Stripe or Adyen [Stripe | Adyen]", { until });
    expect(snoozed()).toEqual([{ item: "pick stripe or adyen", untilMs: until }]);
    await put;
    await backend.hive.putOff("lead", "Name it", "letGo");
    await backend.hive.putOff("lead", "Name it", "restore");
    expect(ops()).toMatchObject([
      { op: "snoozeHiveNeed", chatId: "lead", item: "Pick Stripe or Adyen [Stripe | Adyen]", untilMs: until },
      { op: "snoozeHiveNeed", chatId: "lead", item: "Name it" },
      { op: "snoozeHiveNeed", chatId: "lead", item: "Name it", restore: true },
    ]);
    expect("untilMs" in (ops()[1] ?? {}) || "restore" in (ops()[1] ?? {})).toBe(false);
    expect(snoozed()).toEqual([{ item: "pick stripe or adyen", untilMs: until }]);
    e.answers.Mutate = () => {
      throw new Error("no");
    };
    await expect(backend.hive.putOff("lead", "Name it", "letGo")).rejects.toThrow("Couldn’t put the line off");
    expect(snoozed()).toEqual([{ item: "pick stripe or adyen", untilMs: until }]);
    backend.dispose();
  });

  test("a template is saved tidied and removed on the home engine; one with no name is refused before a call", async () => {
    const e = edge([]);
    const backend = boot(e);
    await e.run(100);
    const t = { id: "my-a", name: " Release  docs ", description: "", purpose: "", rules: ["One", "", "One"], crew: [] };
    await backend.hive.saveTemplate(t);
    await backend.hive.removeTemplate("my-a");
    expect(e.calls.filter((c) => c.method === "Mutate").map((c) => c.params)).toMatchObject([
      { op: "saveHiveTemplate", id: "my-a", name: "Release docs", description: "", purpose: "", rules: ["One"], crew: [] },
      { op: "removeHiveTemplate", id: "my-a" },
    ]);
    await expect(backend.hive.saveTemplate({ ...t, name: " " })).rejects.toThrow("Give the template a name.");
    expect(e.calls.filter((c) => c.method === "Mutate")).toHaveLength(2);
    backend.dispose();
  });

  test("“Track it” sends the bug's host the command to the letter, and shows what the host answered", async () => {
    const e = edge([hiveRow("lead", {}), row("preferences", "hive-outcome:lead", outcome)]);
    e.answers.ApproveHiveOutcome = () => ({ outcome: { ...outcome, status: "tracking", measuring: true } });
    const backend = boot(e);
    await e.run(100);
    expect(backend.workspace.get().hiveOutcomes[0]?.status).toBe("proposed");
    await backend.hive.approveOutcome("lead", { id: "o1", command: COMMAND, every: "hour", timeoutSecs: 200 });
    expect(e.calls.filter((c) => c.method === "ApproveHiveOutcome").map((c) => c.params)).toEqual([{ chatId: "lead", id: "o1", command: COMMAND, every: "hour", timeoutSecs: 200 }]);
    expect(backend.workspace.get().hiveOutcomes[0]).toMatchObject({ status: "tracking", measuring: true });
    backend.dispose();
  });

  test("a host that keeps them is asked while the Overview shows, for one that publishes no row", async () => {
    const e = edge([hiveRow("lead", {})]);
    e.answers.HiveOutcome = () => ({ outcome });
    const backend = boot(e);
    await e.run(100);
    const store = backend.hive.outcome("lead");
    const stop = store.subscribe(() => {});
    await e.run(100);
    expect(e.calls.find((c) => c.method === "HiveOutcome")?.params).toEqual({ chatId: "lead", action: { kind: "get" } });
    expect(store.get().data?.outcome).toMatchObject({ id: "o1", status: "proposed" });
    stop();
    backend.dispose();
  });

  test("a caller without admin is told so by code, and what the person decides goes to the host", async () => {
    const e = edge([hiveRow("lead", {}), row("preferences", "hive-outcome:lead", { ...outcome, status: "tracking", baseline: 14 })]);
    e.answers.HiveOutcome = () => ({ outcome: { ...outcome, status: "active", target: 5, weeklyTurns: 40 } });
    const backend = boot(e);
    await e.run(100);
    e.answers.ApproveHiveOutcome = () => {
      throw new Error("this device needs the admin scope for ApproveHiveOutcome");
    };
    const refused = await backend.hive.approveOutcome("lead", { id: "o1", command: "x", every: "day", timeoutSecs: 1 }).then(() => undefined, (err: { code?: string }) => err);
    expect(refused?.code).toBe("scope");
    await backend.hive.changeOutcome("lead", { kind: "setGoal", id: "o1", target: 5, weeklyTurns: 40 });
    expect(e.calls.filter((c) => c.method === "HiveOutcome").map((c) => c.params)).toEqual([{ chatId: "lead", action: { kind: "setGoal", id: "o1", target: 5, weeklyTurns: 40 } }]);
    e.answers.HiveOutcome = () => ({ outcome: null });
    await backend.hive.changeOutcome("lead", { kind: "end", id: "o1" });
    expect(backend.workspace.get().hiveOutcomes).toEqual([]);
    backend.dispose();
  });

  test("an outcome on a host that doesn't keep them isn't shown, nor asked for", async () => {
    const e = edge([hiveRow("lead", {}), row("preferences", "hive-outcome:lead", outcome)], CAPS.filter((c) => c !== "hive-outcomes-v1"));
    const backend = boot(e);
    await e.run(100);
    expect(backend.workspace.get().hive).toHaveLength(1);
    expect(backend.workspace.get().hiveOutcomes).toEqual([]);
    const stop = backend.hive.outcome("lead").subscribe(() => {});
    await e.run(100);
    expect(e.calls.some((c) => c.method === "HiveOutcome")).toBe(false);
    stop();
    backend.dispose();
  });
});
