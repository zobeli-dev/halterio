import { describe, expect, it } from "vitest";
import { runnerRefusal } from "../runner-policy";
import {
  GPU_UNAVAILABLE,
  SANDBOX_DELETE_RETRY_MS,
  SANDBOX_YIELD_QUIET_MS,
  SANDBOX_YIELD_SILENT_MS,
  placeSandbox,
  secondsAwake,
  sandboxDeleteAt,
  sandboxIdlePlan,
  sandboxIdleSince,
  sandboxLookAt,
  sandboxSize,
  sandboxView,
  shownPorts,
  trimRun,
  type CloudSandboxRecord
} from "./sandboxes";
import { machineSizes } from "./connections";
import { BOAT_SIZES } from "./providers/boat";

const MIN = 60_000;
const DAY = 86_400_000;
const sizes = machineSizes(BOAT_SIZES);
/** An account that may not start the largest. */
const upToLarge = sizes.slice(0, 3);

describe("a running sandbox", () => {
  it("an awake sandbox gives way once its host is done with it, or gone", () => {
    const now = 1_000_000_000;
    const ready = { state: "ready" as const, sandboxId: "bx_1" };
    // The host said it is done: a short pause, then it may be stopped.
    expect(sandboxIdleSince({ ...ready, busy: false, lastActivityAt: now - SANDBOX_YIELD_QUIET_MS + 1 }, now)).toBeUndefined();
    expect(sandboxIdleSince({ ...ready, busy: false, lastActivityAt: now - SANDBOX_YIELD_QUIET_MS }, now)).toBe(now - SANDBOX_YIELD_QUIET_MS);
    // At work, or nothing said yet (an older engine; a start's first seconds):
    // only a host that stopped posting.
    for (const busy of [true, undefined]) {
      expect(sandboxIdleSince({ ...ready, busy, lastActivityAt: now - 60_000 }, now)).toBeUndefined();
      expect(sandboxIdleSince({ ...ready, busy, lastActivityAt: now - SANDBOX_YIELD_SILENT_MS }, now)).toBe(now - SANDBOX_YIELD_SILENT_MS);
    }
    // No post at all: counted from when it woke.
    expect(sandboxIdleSince({ ...ready, awakeSince: now - 10 * 60_000 }, now)).toBe(now - 10 * 60_000);
    // On its way up or down, or without a machine: never.
    for (const state of ["provisioning", "starting", "stopping", "stopped", "deleting", "error"] as const) {
      expect(sandboxIdleSince({ state, sandboxId: "bx_1", busy: false, lastActivityAt: 0 }, now)).toBeUndefined();
    }
    expect(sandboxIdleSince({ state: "ready", busy: false, lastActivityAt: 0 }, now)).toBeUndefined();
  });
});

describe("placement", () => {
  const place = (ask: Parameters<typeof placeSandbox>[1], from = sizes, gpu = false) => placeSandbox(from, ask, gpu, "Boat");

  it("defaults to the default size, or the largest of an account with less", () => {
    expect(place({})).toMatchObject({ ok: true, size: { id: "default" }, clamped: false });
    expect(place({}, sizes.slice(0, 1))).toMatchObject({ ok: true, size: { id: "small" }, clamped: false });
  });

  it("picks the smallest size that fits", () => {
    expect(place({ needs: { vcpu: 1 } })).toMatchObject({ size: { id: "small" }, clamped: false });
    expect(place({ needs: { vcpu: 2, memoryGb: 4 } })).toMatchObject({ size: { id: "small" } });
    expect(place({ needs: { vcpu: 3 } })).toMatchObject({ size: { id: "default" } });
    expect(place({ needs: { memoryGb: 9 } })).toMatchObject({ size: { id: "large" } });
    expect(place({ needs: { vcpu: 2, memoryGb: 12 } })).toMatchObject({ size: { id: "large" } });
  });

  it("clamps needs past what the account can make to its largest", () => {
    expect(place({ needs: { vcpu: 64 } })).toMatchObject({ ok: true, size: { id: "xlarge" }, clamped: true });
    expect(place({ needs: { memoryGb: 32 } }, upToLarge)).toMatchObject({ size: { id: "large" }, clamped: true });
  });

  it("lets an explicit size win over needs, if the account can make it", () => {
    expect(place({ machine: "small", needs: { vcpu: 8 } })).toMatchObject({ size: { id: "small" }, clamped: false });
    expect(place({ machine: "xlarge" }, upToLarge)).toEqual({
      ok: false,
      status: 409,
      error: "machine_unavailable",
      message: "Your Boat account has no machine of that size for this. It can make: 2 cores, 4 GB; 4 cores, 8 GB; 8 cores, 16 GB."
    });
  });

  it("refuses a GPU while the provider has none, and allows it once one does", () => {
    expect(place({ needs: { gpu: true } })).toEqual({ ok: false, status: 422, error: "gpu_unavailable", message: GPU_UNAVAILABLE });
    expect(place({ machine: "small", needs: { gpu: true } })).toMatchObject({ error: "gpu_unavailable" });
    expect(place({ needs: { gpu: false } })).toMatchObject({ ok: true });
    expect(place({ needs: { gpu: true } }, sizes, true)).toMatchObject({ ok: true });
  });

  it("reads a record's size even once the provider no longer sells it", () => {
    expect(sandboxSize(BOAT_SIZES, "large")).toMatchObject({ id: "large", vcpu: 8, memoryGb: 16 });
    expect(sandboxSize(BOAT_SIZES.slice(0, 2), "xlarge")).toMatchObject({ id: "xlarge", vcpu: 4, memoryGb: 8 });
  });
});

describe("idle plan", () => {
  const idle = 15 * MIN;
  const t0 = 1_000_000_000_000;

  it("stops an idle engine with nothing from its host for the window", () => {
    expect(sandboxIdlePlan(t0 + idle, t0, { kind: "idle", since: t0 }, idle)).toEqual({ stop: true, reason: "idle" });
  });

  it("keeps it while the host posted recently, and looks again when the window ends", () => {
    expect(sandboxIdlePlan(t0 + idle, t0 + 10 * MIN, { kind: "idle", since: t0 }, idle)).toEqual({ stop: false, checkAt: t0 + 25 * MIN });
  });

  it("keeps it while the engine was busy recently", () => {
    expect(sandboxIdlePlan(t0 + idle, t0, { kind: "idle", since: t0 + 5 * MIN }, idle)).toEqual({ stop: false, checkAt: t0 + 20 * MIN });
  });

  it("asks a busy engine again in five minutes", () => {
    expect(sandboxIdlePlan(t0 + idle, t0, { kind: "busy" }, idle)).toEqual({ stop: false, checkAt: t0 + 20 * MIN });
  });

  it("goes by the host's posts alone when the engine can't say", () => {
    expect(sandboxIdlePlan(t0 + idle, t0, { kind: "unsupported" }, idle)).toMatchObject({ stop: true });
    expect(sandboxIdlePlan(t0 + idle, t0 + MIN, { kind: "unsupported" }, idle)).toEqual({ stop: false, checkAt: t0 + 16 * MIN });
  });

  it("stops anything with no activity post for six hours, busy or not", () => {
    expect(sandboxIdlePlan(t0 + 6 * 60 * MIN, t0, { kind: "busy" }, idle)).toEqual({ stop: true, reason: "no activity for 6 hours" });
    // A busy recheck never lands past the cap.
    expect(sandboxIdlePlan(t0 + 6 * 60 * MIN - MIN, t0, { kind: "busy" }, idle)).toEqual({ stop: false, checkAt: t0 + 6 * 60 * MIN });
  });

  it("lets one run that is never stopped for being idle, until its host has said nothing for a day", () => {
    for (const kind of ["busy", "unsupported"] as const) {
      expect(sandboxIdlePlan(t0 + 23 * 60 * MIN, t0, { kind }, null)).toEqual({ stop: false, checkAt: t0 + DAY });
      expect(sandboxIdlePlan(t0 + DAY, t0, { kind }, null)).toEqual({ stop: true, reason: "no activity for 24 hours" });
    }
  });

  it("counts the silence from the host's last sign of life, and the idle window not", () => {
    const heard = t0 + 20 * 60 * MIN;
    expect(sandboxIdlePlan(t0 + DAY, t0, { kind: "unsupported" }, null, undefined, heard)).toEqual({ stop: false, checkAt: heard + DAY });
    expect(sandboxIdlePlan(heard, t0, { kind: "unsupported" }, idle, undefined, heard)).toEqual({ stop: true, reason: "idle" });
  });

  it("lets one be silent as long as the person lets it be idle", () => {
    const long = 10 * 60 * MIN;
    expect(sandboxIdlePlan(t0 + 9 * 60 * MIN, t0, { kind: "busy" }, long)).toMatchObject({ stop: false });
    expect(sandboxIdlePlan(t0 + long, t0, { kind: "busy" }, long)).toMatchObject({ stop: true });
  });
});

describe("delete plan", () => {
  const keep = 7 * DAY;
  it("deletes what stayed stopped or failed for the keep window", () => {
    expect(sandboxDeleteAt({ state: "stopped", stoppedAt: 100 }, keep)).toBe(100 + keep);
    expect(sandboxDeleteAt({ state: "error", errorAt: 100, failedAction: "start" }, keep)).toBe(100 + keep);
    expect(sandboxDeleteAt({ state: "ready" }, keep)).toBeUndefined();
    expect(sandboxDeleteAt({ state: "stopping" }, keep)).toBeUndefined();
  });

  it("keeps them for good when the person says so, but not a record without a machine", () => {
    expect(sandboxDeleteAt({ state: "stopped", sandboxId: "m-1", stoppedAt: 100 }, null)).toBeUndefined();
    expect(sandboxDeleteAt({ state: "error", sandboxId: "m-1", errorAt: 100, failedAction: "start" }, null)).toBeUndefined();
    expect(sandboxDeleteAt({ state: "error", errorAt: 100, failedAction: "create" }, null)).toBe(100 + keep);
  });

  it("goes at once when its host is gone, whatever it is doing", () => {
    expect(sandboxDeleteAt({ state: "provisioning", deleteRetryAt: 500 }, null)).toBe(500);
    expect(sandboxDeleteAt({ state: "deleting", deleteRetryAt: 500 }, null)).toBeUndefined();
  });

  it("looks for one that is kept longer than its provider keeps it", () => {
    const s = { state: "stopped" as const, sandboxId: "m-1", stoppedAt: 100 };
    expect(sandboxLookAt(s, keep, 14)).toBeUndefined();
    expect(sandboxLookAt(s, 30 * DAY, 14)).toBe(100 + 14 * DAY);
    expect(sandboxLookAt(s, null, 14)).toBe(100 + 14 * DAY);
    expect(sandboxLookAt({ ...s, goneCheckAt: 20 * DAY }, null, 14)).toBe(20 * DAY);
    expect(sandboxLookAt(s, null, null)).toBeUndefined();
    expect(sandboxLookAt({ state: "ready", sandboxId: "m-1" }, null, 14)).toBeUndefined();
  });

  it("runs a failed delete again an hour later", () => {
    expect(sandboxDeleteAt({ state: "error", errorAt: 100, failedAction: "delete" }, keep)).toBe(100 + SANDBOX_DELETE_RETRY_MS);
    expect(sandboxDeleteAt({ state: "error", errorAt: 100, failedAction: "delete", deleteRetryAt: 500 }, keep)).toBe(500);
  });
});

describe("activity", () => {
  const minted = [
    { port: 3000, url: "https://bx_1-3000.on.boat.dev" },
    { port: 5173, url: "https://bx_1-5173.on.boat.dev" }
  ];
  it("shows only ports the edge minted", () => {
    expect(shownPorts([minted[1]!, minted[1]!], minted)).toEqual([minted[1]]);
    expect(shownPorts([], minted)).toEqual([]);
    expect(shownPorts([{ port: 3000, url: "https://evil.example" }], minted)).toBeUndefined();
    expect(shownPorts([{ port: 8080, url: minted[0]!.url }], minted)).toBeUndefined();
  });

  it("cuts a long command", () => {
    const run = trimRun({ id: "r1", command: "x".repeat(5000), startedAt: 1, exitCode: null });
    expect(run.command).toHaveLength(1000);
    expect(run.command.endsWith("…")).toBe(true);
    expect(run).toMatchObject({ id: "r1", startedAt: 1, exitCode: null });
    expect(trimRun({ id: "r2", command: "npm test", startedAt: 1, endedAt: 2, exitCode: 0 })).toEqual({
      id: "r2",
      command: "npm test",
      startedAt: 1,
      endedAt: 2,
      exitCode: 0
    });
  });
});

describe("view", () => {
  const record: CloudSandboxRecord = {
    id: "sb-00000000-0000-0000-0000-000000000000",
    key: "k1",
    sessionId: "chat-1",
    sessionTitle: "Fix the tests",
    hostDeviceId: "mac-1",
    hostName: "Studio",
    createdAt: 1,
    state: "ready",
    generation: 3,
    machine: "large",
    clamped: true,
    provider: "boat",
    connectionId: "cx-1",
    sandboxId: "bx_1",
    awakeSince: 10_000,
    awakeSeconds: 100,
    stoppedAt: 5,
    address: "wss://bx_1-28655.on.boat.dev",
    deviceId: "dev-1",
    hostKey: "k".repeat(43)
  };

  const large = sandboxSize(BOAT_SIZES, "large");
  const view = (r: CloudSandboxRecord) => sandboxView(r, large, 30_000);

  it("shows what the contract names, and neither the connection nor the machine's id", () => {
    expect(view(record)).toEqual({
      id: record.id,
      sessionId: "chat-1",
      sessionTitle: "Fix the tests",
      hostDeviceId: "mac-1",
      hostName: "Studio",
      state: "ready",
      machine: "large",
      size: { id: "large", vcpu: 8, memoryGb: 16, rate: 1, price: "$0.072 an hour" },
      provider: "boat",
      clamped: true,
      createdAt: 1,
      address: "wss://bx_1-28655.on.boat.dev",
      deviceId: "dev-1",
      awakeSince: 10_000,
      seconds: 120
    });
  });

  it("shows stoppedAt only while stopped, and the failed action only in error", () => {
    expect(view({ ...record, state: "stopped" })).toMatchObject({ stoppedAt: 5 });
    expect(view({ ...record, state: "stopped" })).not.toHaveProperty("awakeSince");
    expect(view({ ...record, state: "error", error: "boom", failedAction: "start" })).toMatchObject({ error: "boom", failedAction: "start" });
    expect(view({ ...record, failedAction: "start" })).not.toHaveProperty("failedAction");
  });
});

it("counts the seconds awake of every run", () => {
  expect(secondsAwake({}, 5_000)).toBe(0);
  expect(secondsAwake({ awakeSeconds: 60 }, 5_000)).toBe(60);
  expect(secondsAwake({ awakeSeconds: 60, awakeSince: 1_000 }, 5_000)).toBe(64);
});

describe("a Cloud computer's sandbox token", () => {
  const auth = { kind: "runner" as const, userId: "u1", orgId: "org1", deviceId: "dev-cc", scope: "sandbox" as const };
  const refusal = (method: string, path: string) => runnerRefusal(auth, method, new URL(`https://edge.test${path}`));

  it("reaches the sandbox routes and nothing else", () => {
    expect(refusal("GET", "/cloud/org1/sandboxes")).toBeUndefined();
    expect(refusal("POST", "/cloud/org1/sandboxes")).toBeUndefined();
    expect(refusal("DELETE", "/cloud/org1/sandboxes/sb-1")).toBeUndefined();
    expect(refusal("POST", "/cloud/org1/sandboxes/sb-1/pair")).toBeUndefined();
    for (const [method, path] of [
      ["GET", "/cloud/org1"],
      ["GET", "/cloud/org1/computers"],
      ["POST", "/cloud/org1/computers"],
      ["GET", "/cloud/org1/providers"],
      ["PUT", "/cloud/org1/providers/boat"],
      ["POST", "/cloud/org1/providers/boat/connect"],
      ["DELETE", "/cloud/org1/providers/boat"],
      ["POST", "/cloud/org1/sessions"],
      ["POST", "/vault/org1/grant"],
      ["GET", "/account/devices"],
      ["GET", "/device/dev-cc/ws"],
      ["GET", "/registry/org1/rows"],
      ["POST", "/runner/heartbeat"],
      ["GET", "/chat2/c1/ws"]
    ] as const) {
      expect(refusal(method, path), `${method} ${path}`).toBe("this token may only manage the Cloud sandboxes its computer hosts");
    }
  });

  it("is not something the other runner tokens get", () => {
    const path = new URL("https://edge.test/cloud/org1/sandboxes");
    expect(runnerRefusal({ ...auth, scope: undefined }, "GET", path)).toBeDefined();
    expect(runnerRefusal({ ...auth, scope: "vault" }, "GET", path)).toBeDefined();
    expect(runnerRefusal({ ...auth, scope: "link" }, "GET", path)).toBeDefined();
    expect(runnerRefusal({ kind: "user", userId: "u1", orgId: "org1" }, "GET", path)).toBeUndefined();
  });
});
