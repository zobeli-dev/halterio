import { describe, expect, it } from "vitest";
import {
  HEARTBEAT_STALE_MS,
  idleDecision,
  sessionCheckAt,
  sessionIdleSince,
  parseTtlSeconds,
  shouldExtendTtl,
  tokenTimestampCheck,
  workflowInstanceId
} from "./policy";

describe("runner token timestamps", () => {
  const now = 1_800_000_000_000;
  it("accepts ±120 s and strictly increasing", () => {
    expect(tokenTimestampCheck(now - 119_000, undefined, now)).toBe("ok");
    expect(tokenTimestampCheck(now + 119_000, now - 1, now)).toBe("ok");
    expect(tokenTimestampCheck(now - 121_000, undefined, now)).toBe("stale");
    expect(tokenTimestampCheck(now + 121_000, undefined, now)).toBe("stale");
    expect(tokenTimestampCheck(now, now, now)).toBe("replay");
    expect(tokenTimestampCheck(now - 5, now, now)).toBe("replay");
    expect(tokenTimestampCheck(1.5, undefined, now)).toBe("stale");
  });
});

describe("idle decision", () => {
  const idleMs = 20 * 60_000;
  const now = 1_800_000_000_000;
  it("sleeps after the idle window with nothing running", () => {
    expect(idleDecision({ now, idleMs, lastActiveAt: now - idleMs, lastHeartbeatAt: now - 30_000, activeRuns: 0, clients: 0 })).toEqual({ sleep: true });
    expect(idleDecision({ now, idleMs, lastActiveAt: now - 60_000, lastHeartbeatAt: now, activeRuns: 0, clients: 0 })).toEqual({
      sleep: false,
      checkAt: now - 60_000 + idleMs
    });
  });
  it("stays awake while a fresh heartbeat reports runs or clients", () => {
    const busy = idleDecision({ now, idleMs, lastActiveAt: now - 2 * idleMs, lastHeartbeatAt: now - 10_000, activeRuns: 1, clients: 0 });
    expect(busy).toEqual({ sleep: false, checkAt: now + idleMs });
    expect(idleDecision({ now, idleMs, lastActiveAt: now - 2 * idleMs, lastHeartbeatAt: now, activeRuns: 0, clients: 2 }).sleep).toBe(false);
  });
  it("ignores a stale heartbeat's busy report (dead engine)", () => {
    expect(
      idleDecision({ now, idleMs, lastActiveAt: now - idleMs, lastHeartbeatAt: now - HEARTBEAT_STALE_MS, activeRuns: 3, clients: 1 })
    ).toEqual({ sleep: true });
  });
});

describe("a session that may give way", () => {
  const now = 1_800_000_000_000;
  const idle = { state: "ready" as const, awakeSince: now - 7_200_000, lastActiveAt: now - 3_600_000, lastHeartbeatAt: now, activeRuns: 0, clients: 0 };
  it("is up, with nothing running and nobody on it, or its engine gone", () => {
    expect(sessionIdleSince(idle, now)).toBe(idle.lastActiveAt);
    expect(sessionIdleSince({ ...idle, activeRuns: 1 }, now)).toBeUndefined();
    expect(sessionIdleSince({ ...idle, clients: 1 }, now)).toBeUndefined();
    expect(sessionIdleSince({ ...idle, activeRuns: 1, lastHeartbeatAt: now - HEARTBEAT_STALE_MS }, now)).toBe(idle.lastActiveAt);
    for (const state of ["starting", "provisioning", "error", "stopping"] as const) expect(sessionIdleSince({ ...idle, state }, now)).toBeUndefined();
  });
  it("isn't one that just woke, whatever its engine said before it slept", () => {
    const woke = { ...idle, awakeSince: now - 40_000, lastActiveAt: now - 5_000, lastHeartbeatAt: now - 3_600_000 };
    expect(sessionIdleSince(woke, now)).toBeUndefined();
    expect(sessionIdleSince(woke, now + 60_000)).toBe(woke.lastActiveAt);
  });
});

describe("a session that is never stopped for being idle", () => {
  const now = 1_800_000_000_000;
  const day = 24 * 3_600_000;
  it("runs on, but not once its engine has said nothing for a day", () => {
    const s = { lastActiveAt: now - 5 * day, lastHeartbeatAt: now - 60_000 };
    expect(sessionCheckAt(s, null)).toBe(s.lastHeartbeatAt + day);
    expect(idleDecision({ now, idleMs: null, ...s, activeRuns: 0, clients: 0 })).toEqual({ sleep: false, checkAt: s.lastHeartbeatAt + day });
    expect(idleDecision({ now, idleMs: null, lastActiveAt: now - 5 * day, lastHeartbeatAt: now - day, activeRuns: 1, clients: 0 })).toEqual({ sleep: true });
  });
});

describe("TTL extension and config parsing", () => {
  it("extends a TTL'd busy sandbox at most every 10 minutes", () => {
    const now = 1_800_000_000_000;
    expect(shouldExtendTtl({ ttlSeconds: 7200, busy: true, idleMs: 15 * 60_000, lastExtendedAt: undefined, now })).toBe(true);
    expect(shouldExtendTtl({ ttlSeconds: 7200, busy: true, idleMs: 15 * 60_000, lastExtendedAt: now - 9 * 60_000, now })).toBe(false);
    expect(shouldExtendTtl({ ttlSeconds: 7200, busy: true, idleMs: 15 * 60_000, lastExtendedAt: now - 10 * 60_000, now })).toBe(true);
    expect(shouldExtendTtl({ ttlSeconds: 7200, busy: false, idleMs: 15 * 60_000, lastExtendedAt: undefined, now })).toBe(false);
    expect(shouldExtendTtl({ ttlSeconds: null, busy: true, idleMs: 15 * 60_000, lastExtendedAt: undefined, now })).toBe(false);
  });
  it("extends an idle one that is let run longer than its provider would", () => {
    const now = 1_800_000_000_000;
    const at = (minutes: number, idleMs: number | null) => shouldExtendTtl({ ttlSeconds: 7200, busy: false, idleMs, lastExtendedAt: now - minutes * 60_000, now });
    expect([at(39, null), at(40, null)]).toEqual([false, true]);
    expect([at(41, 60 * 60_000), at(41, 61 * 60_000)]).toEqual([false, true]);
  });
  it("parses CLOUD_TTL_SECONDS", () => {
    expect(parseTtlSeconds(undefined)).toBeNull();
    expect(parseTtlSeconds("")).toBeNull();
    expect(parseTtlSeconds("null")).toBeNull();
    expect(parseTtlSeconds("7200")).toBe(7200);
    expect(parseTtlSeconds("-1")).toBeNull();
  });
  it("derives deterministic workflow ids per (device, generation)", () => {
    expect(workflowInstanceId("provision", "cloud-abc", 3)).toBe("prov-cloud-abc-3");
    expect(workflowInstanceId("wake", "cloud-abc", 4)).toBe("wake-cloud-abc-4");
    expect(workflowInstanceId("sleep", "cloud-abc", 4)).toBe(workflowInstanceId("sleep", "cloud-abc", 4));
    // Cloudflare caps instance ids at 100 chars; a uuid device id leaves room.
    expect(workflowInstanceId("provision", `cloud-${crypto.randomUUID()}`, 1_000_000).length).toBeLessThanOrEqual(64);
  });
});
