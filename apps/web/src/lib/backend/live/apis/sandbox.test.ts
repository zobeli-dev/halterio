// The sandbox API's host calls against a scripted core: reading an ended run from its end
// (and an older host that ignores `fromEnd`), and a dropped watch resuming from the host's
// own `nextOffset`.

import { describe, expect, test } from "bun:test";
import type { Core } from "../core";
import type { LiveApiDeps } from "./deps";
import { sandbox } from "./sandbox";

const CHAT = "chat-1";
const HOST = "mac-1";

interface StreamSpec {
  params(): Record<string, unknown>;
  onItem(item: unknown): void;
  onOpen?(): void;
}

function rig(answer: (params: Record<string, unknown>) => unknown) {
  const calls: Record<string, unknown>[] = [];
  const streams: StreamSpec[] = [];
  const core = {
    clock: { now: () => 0, setTimeout: () => 0, clearTimeout: () => undefined },
    workspace: { get: () => ({ byId: new Map([[CHAT, { deviceId: HOST, sandbox: { hostDeviceId: HOST } }]]) }) },
    localChats: { get: () => undefined },
    auth: { get: () => ({ status: "signedIn" }) },
    hostCall: async (_host: string, _action: string, _method: string, params: Record<string, unknown>) => {
      calls.push(params);
      return answer(params);
    },
    stream: (spec: StreamSpec) => {
      streams.push(spec);
      return { stop: () => undefined };
    },
    routeTo: () => ({ key: HOST }),
  } as unknown as Core;
  return { api: sandbox({ core } as unknown as LiveApiDeps), calls, streams };
}

describe("sandbox API (live)", () => {
  test("an ended run's first page is its end, where the host says it starts", async () => {
    const { api, calls } = rig(() => ({ runId: "r", data: "end\n", offset: 950, nextOffset: 1_000, total: 1_000, done: true, live: false }));
    const page = await api.output(CHAT, "r", "end", 50);
    expect(calls).toEqual([{ chatId: CHAT, runId: "r", offset: 0, limit: 50, fromEnd: true }]);
    expect(page).toMatchObject({ offset: 950, nextOffset: 1_000, data: "end\n" });
  });

  test("an older host reads from 0 instead: it is asked again from the end", async () => {
    const { api, calls } = rig((p) => ({ runId: "r", data: "x", offset: p.offset, nextOffset: (p.offset as number) + 50, total: 1_000, done: false, live: false }));
    const page = await api.output(CHAT, "r", "end", 50);
    expect(calls[1]).toEqual({ chatId: CHAT, runId: "r", offset: 950, limit: 50 });
    expect(page.offset).toBe(950);
  });

  test("short output read from the end isn't asked twice", async () => {
    const { api, calls } = rig(() => ({ runId: "r", data: "ok\n", offset: 0, nextOffset: 3, total: 3, done: true, live: false }));
    await api.output(CHAT, "r", "end", 50);
    expect(calls).toHaveLength(1);
  });

  test("a dropped watch resumes from the last item's nextOffset, not from the caller's count", () => {
    const { api, streams } = rig(() => ({}));
    const seen: [number, string, number | undefined][] = [];
    api.watchRun(CHAT, "r", () => 3, { onOutput: (o, d, n) => seen.push([o, d, n]), onEnd: () => undefined });
    const spec = streams[0];
    if (!spec) throw new Error("no stream");
    expect(spec.params()).toEqual({ chatId: CHAT, runId: "r", offset: 3 });
    // Lossy text: the host's 7 bytes are what count.
    spec.onItem({ event: "output", offset: 3, nextOffset: 10, data: "a�b" });
    expect(seen).toEqual([[3, "a�b", 10]]);
    expect(spec.params()).toEqual({ chatId: CHAT, runId: "r", offset: 10 });
  });

  test("a named sandbox's calls carry its name; the first's carry none", async () => {
    const { api, calls, streams } = rig((p) => (p.runId !== undefined ? { id: p.runId, command: "x", startedAt: 1 } : { applied: true, files: [] }));
    await api.runs(CHAT);
    await api.runs(CHAT, "shard-3");
    await api.patch(CHAT, "drop", "shard-3");
    await api.release(CHAT, { delete: true, sandbox: "shard-3" });
    await api.release(CHAT);
    await api.stopRun(CHAT, "r", "shard-3");
    api.watchRun(CHAT, "r", () => 0, { onOutput: () => undefined, onEnd: () => undefined }, "shard-3");
    expect(calls).toEqual([
      { chatId: CHAT },
      { chatId: CHAT, sandbox: "shard-3" },
      { chatId: CHAT, sandbox: "shard-3", action: "drop" },
      { chatId: CHAT, sandbox: "shard-3", delete: true },
      { chatId: CHAT, delete: false },
      { chatId: CHAT, runId: "r", sandbox: "shard-3" },
    ]);
    expect(streams[0]?.params()).toEqual({ chatId: CHAT, runId: "r", sandbox: "shard-3", offset: 0 });
  });

  test("an older host's items (no nextOffset) leave the offset to the caller", () => {
    const { api, streams } = rig(() => ({}));
    let end = 0;
    api.watchRun(CHAT, "r", () => end, { onOutput: (o, d) => (end = o + d.length), onEnd: () => undefined });
    streams[0]?.onItem({ event: "output", offset: 0, data: "abc" });
    expect(streams[0]?.params()).toEqual({ chatId: CHAT, runId: "r", offset: 3 });
  });
});
