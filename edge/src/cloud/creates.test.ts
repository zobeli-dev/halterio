import { describe, expect, it } from "vitest";
import type { ConnectionBook } from "./connections";
import { OpenCreates, sessionCreateKey, type OpenCreate } from "./creates";
import { Pass } from "./pace";

/** An account where every name finds `found`. */
const rig = (found: string | undefined, records: { takes?: boolean; held?: boolean; stays?: boolean } = {}) => {
  const deleted: string[] = [];
  const provider = {
    lookup: async () => found,
    delete: async (id: string) => {
      deleted.push(id);
      return {};
    }
  };
  const connections = { reachable: async () => true, provider: () => provider, nextTry: () => 0 } as unknown as ConnectionBook;
  const storage = { put: async () => undefined, delete: async () => true } as unknown as DurableObjectStorage;
  const creates = new OpenCreates({
    storage,
    connections,
    take: async () => records.takes ?? false,
    held: () => records.held ?? false,
    mayDelete: () => !records.stays,
    armAlarm: async () => undefined
  });
  const begin = (generation: number) => {
    const key = sessionCreateKey("cloud-1", generation);
    return creates.begin({ key, kind: "session", recordId: "chat-1", provider: "boat", connectionId: "cx-1" }).then(() => key);
  };
  const open = (creates as unknown as { open: Map<string, OpenCreate> }).open;
  return { creates, begin, deleted, open };
};
const LATER = Date.now() + 24 * 3_600_000;

describe("a machine found for a lost create", () => {
  it("is deleted when no record takes it", async () => {
    const { creates, begin, deleted, open } = rig("m-1");
    await creates.lose(await begin(1));
    await creates.alarm(new Pass(LATER));
    expect(deleted).toEqual(["m-1"]);
    expect(open.size).toBe(0);
  });

  it("is left alone when a record has it", async () => {
    const { creates, begin, deleted, open } = rig("m-1", { held: true });
    await creates.lose(await begin(1));
    await creates.alarm(new Pass(LATER));
    expect(deleted).toEqual([]);
    expect(open.size).toBe(0);
  });

  it("stays, and is written down, where its record is one the person keeps", async () => {
    const { creates, begin, deleted, open } = rig("m-1", { stays: true });
    const lost = await begin(1);
    await creates.lose(lost);
    for (let i = 0; i < 2; i++) await creates.alarm(new Pass(LATER));
    expect(deleted).toEqual([]);
    expect(open.get(lost)).toMatchObject({ sandboxId: "m-1" });
  });

  it("isn't deleted while its record has another create at work, unless it is certainly its own", async () => {
    const { creates, begin, deleted, open } = rig("m-1");
    const lost = await begin(1);
    await creates.lose(lost);
    const next = await begin(2);
    const now = open.get(lost)!.lookAt!;
    await creates.alarm(new Pass(now));
    expect(deleted).toEqual([]);
    expect(open.get(lost)!.lookAt).toBeGreaterThan(now);
    await creates.end(next);
    await creates.alarm(new Pass(open.get(lost)!.lookAt!));
    expect(deleted).toEqual(["m-1"]);

    const own = rig(undefined);
    const known = await own.begin(1);
    await own.creates.lose(known, "m-2");
    await own.begin(2);
    await own.creates.alarm(new Pass(own.open.get(known)!.lookAt!));
    expect(own.deleted).toEqual(["m-2"]);
  });
});
