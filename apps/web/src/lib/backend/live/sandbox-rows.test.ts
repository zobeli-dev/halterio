// Sandbox rows (`cloud-sandbox:<chatId>`, docs/design/cloud-sandboxes.md §10.2) from the
// registry to the session they belong to.

import { describe, expect, test } from "bun:test";
import { buildWorkspace } from "../../model/view";
import { RegistryReplica, type RegistryRow } from "../../protocol/registry-replica";
import { projectRegistry } from "./workspace";

const clock = `${String(1000).padStart(13, "0")}-000000-host`;
const row = (kind: string, id: string, fields: Record<string, unknown>): RegistryRow => ({
  kind,
  id,
  seq: 1,
  deleted: false,
  fields: fields as RegistryRow["fields"],
  clocks: Object.fromEntries(Object.keys(fields).map((k) => [k, clock])),
});

describe("sandbox rows", () => {
  test("a record lands on its session; one for an unknown session shows nowhere", () => {
    const replica = new RegistryReplica("web-1-aaaa");
    replica.applyState(
      {
        t: "state",
        seq: 1,
        full: true,
        rows: [
          row("chats", "s1", { id: "s1", deviceId: "d1" }),
          row("chats", "s2", { id: "s2", deviceId: "d1" }),
          row("preferences", "cloud-sandbox:s1", { hostDeviceId: "d1", state: "idle", cores: 4, memoryGb: 8, seconds: 900, message: null, run: null }),
          row("preferences", "cloud-sandbox:gone", { hostDeviceId: "d1", state: "running" }),
          row("preferences", "cloud-sandbox:s2", { state: "idle" }),
        ],
      },
      1000,
    );
    const reg = projectRegistry(replica);
    expect(reg.sandboxes.map((s) => s.sessionId).sort()).toEqual(["gone", "s1"]);
    const ws = buildWorkspace({ devices: [], spaces: [], chats: reg.chats, sessions: [], sandboxes: reg.sandboxes, now: 2000 });
    expect(ws.byId.get("s1")?.sandbox).toMatchObject({ state: "idle", cores: 4, memoryGb: 8, seconds: 900 });
    expect(ws.byId.get("s2")?.sandbox).toBeUndefined();
    // The same row parses to the same object: rows re-render only on change.
    const first = reg.sandboxes.find((s) => s.sessionId === "s1");
    expect(first).toBeDefined();
    expect(projectRegistry(replica).sandboxes.find((s) => s.sessionId === "s1") === first).toBe(true);
  });
});
