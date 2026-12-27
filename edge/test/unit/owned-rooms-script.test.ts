// scripts/owned-rooms.mjs against a small Cloudflare and a small edge.
import { describe, expect, it } from "vitest";
// @ts-expect-error a plain script
import { leftToDo, sweep } from "../../scripts/owned-rooms.mjs";

type Report = Record<string, Record<"listed" | "unlisted" | "none" | "failed", string[]>>;
const ACCOUNT = "the-account";

/** `rooms` by namespace id; the edge knows an owner for ids that start with
 * "own", and lists them when asked to write. */
const world = (rooms: Record<string, { id: string; hasStoredData?: boolean }[]>) => {
  const listed = new Set<string>();
  const calls: { url: string; auth: string | null; body?: { kind: string; ids: string[]; write: boolean } }[] = [];
  let busy = 0;
  const fetch = async (url: string, init: RequestInit = {}): Promise<Response> => {
    const auth = new Headers(init.headers).get("authorization");
    const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
    calls.push({ url, auth, ...(body ? { body } : {}) });
    if (busy > 0) {
      busy--;
      return new Response("busy", { status: 429 });
    }
    const at = new URL(url);
    if (at.origin === "https://edge.test") {
      if (body.write) for (const id of body.ids) if (id.startsWith("own")) listed.add(id);
      return Response.json({ rooms: body.ids.map((id: string) => ({ id, ownership: !id.startsWith("own") ? "none" : listed.has(id) ? "listed" : "unlisted" })) });
    }
    const [, namespace, objects] = /\/accounts\/the-account\/workers\/durable_objects\/namespaces(?:\/([^/]+)\/(objects))?$/.exec(at.pathname)!;
    if (!objects) {
      const others = Array.from({ length: 100 }, (_, i) => ({ id: `other-${i}`, class: "ChatRoom", script: "someone-else" }));
      const ours = [...CLASS_NAMES, "BotIndex"].map((name) => ({ id: `ns-${name}`, class: name, script: "halterio-edge" }));
      return Response.json({ result: at.searchParams.get("page") === "1" ? others : ours });
    }
    // Two objects a page, whatever was asked for.
    const from = Number(at.searchParams.get("cursor") ?? "0");
    const all = rooms[namespace!] ?? [];
    return Response.json({ result: all.slice(from, from + 2), result_info: { cursor: from + 2 < all.length ? `${from + 2}` : "" } });
  };
  const run = (write: boolean, script = "halterio-edge"): Promise<Report> =>
    sweep({ fetch, sleep: async () => undefined, log: () => undefined, token: "cf-token", account: ACCOUNT, key: "the-key" }, { script, url: "https://edge.test", write });
  return { calls, run, listed, beBusy: (times: number) => void (busy = times) };
};
const room = (id: string, hasStoredData = true) => ({ id, hasStoredData });
const CLASS_NAMES = ["ChatRoom", "SessionRoom", "DeviceRoom", "RegistryRoom", "PreviewRoom"];
const NOTHING = { listed: [], unlisted: [], none: [], failed: [] };

describe("owned-rooms.mjs", () => {
  it("reads every page, skips empty rooms, and writes only when told to", async () => {
    const w = world({
      // Cloudflare doesn't always say whether an object stores anything.
      "ns-ChatRoom": [room("own-1"), room("empty", false), { id: "own-2" }, room("lost-1"), room("own-3")],
      "ns-DeviceRoom": [room("own-4")]
    });
    const look = await w.run(false);
    expect(look.chat).toEqual({ listed: [], unlisted: ["own-1", "own-2", "own-3"], none: ["lost-1"], failed: [] });
    expect(look.device!.unlisted).toEqual(["own-4"]);
    for (const kind of ["session", "registry", "preview"]) expect(look[kind]).toEqual(NOTHING);
    expect(w.listed.size).toBe(0);
    const done = await w.run(true);
    expect(done.chat!.listed).toEqual(["own-1", "own-2", "own-3"]);
    expect(done.chat!.unlisted).toEqual([]);
    // Each side only ever sees its own secret.
    for (const call of w.calls) expect(call.auth).toBe(call.url.startsWith("https://edge.test/") ? "Bearer the-key" : "Bearer cf-token");
  });

  it("asks about 50 rooms at a time at most", async () => {
    const w = world({ "ns-ChatRoom": [] });
    const many = Array.from({ length: 120 }, (_, i) => room(`own-${i}`));
    // One big page.
    const report: Report = await sweep(
      {
        fetch: async (url: string, init: RequestInit) => {
          if (url.includes("/ns-ChatRoom/objects")) return Response.json({ result: many, result_info: {} });
          const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
          if (body) expect(body.ids.length).toBeLessThanOrEqual(50);
          if (body) return Response.json({ rooms: body.ids.map((id: string) => ({ id, ownership: "listed" })) });
          return Response.json({ result: url.includes("/objects") ? [] : CLASS_NAMES.map((name) => ({ id: `ns-${name}`, class: name, script: "halterio-edge" })) });
        },
        sleep: async () => undefined, log: () => undefined, token: "t", account: ACCOUNT, key: "k"
      },
      { script: "halterio-edge", url: "https://edge.test", write: false }
    );
    expect(report.chat!.listed).toHaveLength(120);
    expect(w.calls).toEqual([]);
  });

  it("is ready only when nothing is left to look at", () => {
    const report = { chat: NOTHING, session: NOTHING, device: NOTHING, registry: NOTHING, preview: NOTHING };
    expect(leftToDo(report)).toEqual([]);
    expect(leftToDo({ ...report, preview: { ...NOTHING, unlisted: ["a"] } })).toEqual([expect.stringContaining("1 rooms aren't on")]);
    expect(leftToDo({ ...report, chat: { ...NOTHING, failed: ["a"] } })).toEqual([expect.stringContaining("run it again")]);
    // Directories and ticket rooms are of the registry's class: no owner to know.
    expect(leftToDo({ ...report, registry: { ...NOTHING, none: ["a", "b"] } })).toEqual([]);
    const lost = { ...report, chat: { ...NOTHING, none: ["a", "b"] }, device: { ...NOTHING, none: ["c"] } };
    expect(leftToDo(lost)).toEqual([expect.stringContaining("--ownerless 3")]);
    expect(leftToDo(lost, 2)).toHaveLength(1);
    expect(leftToDo(lost, 3)).toEqual([]);
  });

  it("waits out a busy moment, and stops on an unknown Worker", async () => {
    const w = world({ "ns-ChatRoom": [room("own-1")] });
    w.beBusy(2);
    expect((await w.run(false)).chat!.unlisted).toEqual(["own-1"]);
    w.beBusy(99);
    await expect(w.run(false)).rejects.toThrow("HTTP 429");
    w.beBusy(0);
    await expect(w.run(false, "halterio-edge-typo")).rejects.toThrow("halterio-edge-typo has no ChatRoom");
  });
});
