/** A session room's nightly backup. The document library doesn't load in the
 * workerd tier, so the alarm runs here on a stand-in for the room. */
import { LoroDoc } from "loro-crdt";
import { expect, it } from "vitest";
import { SessionRoom } from "../../src/session-room";

const room = (during: { put?: () => void; delete?: () => void }) => {
  const doc = new LoroDoc();
  const type = (text: string) => (doc.getText("t").insert(0, text), doc.commit());
  type("first");
  const meta = new Map([["chatId", "c1"], ["backupDirty", "1"]]);
  const log: string[] = [];
  const it = Object.assign(Object.create(SessionRoom.prototype) as object, {
    writes: 0,
    pending: [],
    pendingBytes: 0,
    env: {
      BLOBS: {
        put: async (key: string) => (log.push(`put ${key}`), during.put?.()),
        delete: async (key: string) => (log.push(`delete ${key}`), during.delete?.())
      }
    },
    getMeta: (key: string) => meta.get(key),
    setMeta: (key: string, value: string) => void meta.set(key, value),
    flush: async () => undefined,
    ensureDoc: async () => doc,
    trimHistoryIfDue: async () => undefined,
    knownOwner: () => "u1",
    scheduleFlush: () => undefined,
    markActivity: () => undefined
  }) as unknown as { alarm(): Promise<void>; recordLoroUpdates(updates: Uint8Array[]): void };
  return { it, meta, log, write: () => (type("more "), it.recordLoroUpdates([new Uint8Array([1])])) };
};

it("goes under the owner's id, and from where it was before", async () => {
  const { it: self, meta, log } = room({});
  await self.alarm();
  expect(log).toEqual(["put backup/c1/u1/latest.loro", "delete backup/c1/latest.loro"]);
  expect(meta.get("backupDirty")).toBe("0");
  await self.alarm();
  expect(log).toHaveLength(2);
});

it.each(["put", "delete"] as const)("leaves what comes in during the %s for the next one", async (when) => {
  let write = () => {};
  const one = room({ [when]: () => (write(), (write = () => {})) });
  write = one.write;
  await one.it.alarm();
  expect(one.meta.get("backupDirty")).toBe("1");
  await one.it.alarm();
  expect(one.meta.get("backupDirty")).toBe("0");
  expect(one.log.filter((l) => l.startsWith("put"))).toHaveLength(2);
});
