import { describe, expect, it } from "vitest";
import { runnerRefusal } from "../runner-policy";
import { CLOUD_USE_DEFAULTS, agentMaximumMessage, autoStopNote, cloudUse, makeRoom, parseUseChange, runningWarning, silenceCapMs, stoppedDiskNote } from "./cloud-use";
import { LOOKED_UP, PASS_SHARE, Pass, busyRecheckMs, mapLimit, toLookUp } from "./pace";

const HOUR = 3_600_000;

describe("the setting", () => {
  it("has its defaults without one, or for what isn't set or doesn't fit", () => {
    expect(cloudUse(undefined)).toEqual({ maxRunning: null, warnAt: 8, computerIdleMinutes: 30, sandboxIdleMinutes: 15, deleteStoppedDays: 7, providerSignIns: true });
    expect(cloudUse({ maxRunning: 3, sandboxIdleMinutes: null })).toEqual({ ...CLOUD_USE_DEFAULTS, maxRunning: 3, sandboxIdleMinutes: null });
    expect(cloudUse({ providerSignIns: false })).toEqual({ ...CLOUD_USE_DEFAULTS, providerSignIns: false });
    expect(cloudUse({ providerSignIns: "no" as unknown as boolean }).providerSignIns).toBe(true);
    expect(cloudUse({ computerIdleMinutes: 1, warnAt: "9" as unknown as number })).toEqual(CLOUD_USE_DEFAULTS);
  });

  it("takes any of its fields, in bounds or null, and leaves the rest of a body alone", () => {
    expect(parseUseChange({ maxRunning: 1, warnAt: 1000, running: 3, warning: "x" })).toEqual({ ok: true, change: { maxRunning: 1, warnAt: 1000 } });
    expect(parseUseChange({ maxRunning: null, computerIdleMinutes: 5, sandboxIdleMinutes: 1440, deleteStoppedDays: 365 })).toMatchObject({ ok: true });
    expect(parseUseChange({ providerSignIns: false })).toEqual({ ok: true, change: { providerSignIns: false } });
  });

  it("names the field that is out of bounds", () => {
    const bad: [string, unknown][] = [["maxRunning", 0], ["maxRunning", 1001], ["warnAt", 0], ["computerIdleMinutes", 4], ["sandboxIdleMinutes", 1441], ["deleteStoppedDays", 366], ["deleteStoppedDays", 1.5], ["warnAt", "8"], ["maxRunning", true], ["providerSignIns", 1], ["providerSignIns", null]];
    for (const [field, value] of bad) {
      const parsed = parseUseChange({ [field]: value });
      expect(parsed.ok, field).toBe(false);
      expect(!parsed.ok && parsed.message).toContain(field);
    }
    expect(parseUseChange({})).toMatchObject({ ok: false });
    expect(parseUseChange({ running: 3 })).toMatchObject({ ok: false });
  });

  it("is no runner's to change", () => {
    for (const scope of [undefined, "vault", "link", "sandbox"] as const) {
      expect(runnerRefusal({ kind: "runner", userId: "u", orgId: "o", deviceId: "d", ...(scope ? { scope } : {}) }, "PUT", new URL("https://edge/cloud/o/use")), String(scope)).toBeDefined();
    }
  });
});

describe("making room at the person's maximum", () => {
  const m = (item: string, idleSince?: number) => ({ item, ...(idleSince === undefined ? {} : { idleSince }) });
  it("needs none without a maximum or below it", () => {
    expect(makeRoom([m("a"), m("b")], null)).toEqual([]);
    expect(makeRoom([m("a")], 2)).toEqual([]);
  });
  it("takes the longest idle first, all it needs or none", () => {
    expect(makeRoom([m("a"), m("b", 20), m("c", 10)], 3)).toEqual(["c"]);
    // The maximum was lowered: down to it, or not at all.
    expect(makeRoom([m("a", 30), m("b", 20), m("c", 10)], 2)).toEqual(["c", "b"]);
    expect(makeRoom([m("a"), m("b", 20), m("c", 10)], 1)).toBeUndefined();
    expect(makeRoom([m("a")], 1)).toBeUndefined();
  });
});

describe("what people read", () => {
  it("warns from the count they set on, naming each account once", () => {
    const boat = (n: number) => Array.from({ length: n }, () => "Boat");
    expect(runningWarning(boat(7), 8)).toBeUndefined();
    expect(runningWarning(boat(900), null)).toBeUndefined();
    expect(runningWarning([], 1)).toBeUndefined();
    expect(runningWarning(boat(9), 8)).toBe("9 machines are running in your Boat account. Boat bills you for each one.");
    expect(runningWarning(boat(1), 1)).toBe("1 machine is running in your Boat account. Boat bills you for it.");
    expect(runningWarning(["Freestyle", ...boat(8)], 8)).toBe("9 machines are running in your Boat and Freestyle accounts. Each provider bills you for its own.");
    expect(runningWarning(["Railway", "Freestyle", "Boat"], 3)).toContain("in your Boat, Freestyle and Railway accounts.");
  });
  it("says whose number the maximum is, and never “Settings →”", () => {
    expect(agentMaximumMessage(4)).toBe("Agents may run 4 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, on the Cloud page of Settings.");
    expect(agentMaximumMessage(1)).toContain("Agents may run 1 machine at once, and it is busy.");
    expect(agentMaximumMessage(1)).not.toContain("→");
  });
  it("says which provider doesn't keep a stopped machine as long", () => {
    const boat = { name: "Boat", days: 14 };
    expect(stoppedDiskNote([boat, { name: "Freestyle", days: null }], 14)).toBeUndefined();
    expect(stoppedDiskNote([boat, boat, { name: "Freestyle", days: null }], 30)).toBe("Boat deletes a stopped machine after 14 days.");
    expect(stoppedDiskNote([{ name: "Railway", days: 30 }, boat], null)).toBe("Boat deletes a stopped machine after 14 days. Railway deletes a stopped machine after 30 days.");
  });
  it("says where never can't be promised", () => {
    expect(autoStopNote([])).toBeUndefined();
    expect(autoStopNote(["Boat"])).toBe("Your Boat account stops every machine after a while. Halterio keeps putting that off, but can’t rule it out.");
    expect(autoStopNote(["Daytona", "Boat"])).toContain("Your Boat and Daytona accounts stop every machine");
  });
});

describe("a silent host", () => {
  it("has six hours, as long as the person's idle window, or a day", () => {
    expect([15 * 60_000, 6 * HOUR, 10 * HOUR, 24 * HOUR, null].map(silenceCapMs)).toEqual([6 * HOUR, 6 * HOUR, 10 * HOUR, 24 * HOUR, 24 * HOUR]);
  });
});

describe("many machines", () => {
  it("are done a few at a time, the longest due first, the rest next time", async () => {
    const pass = new Pass(1_000);
    let now = 0;
    let most = 0;
    const seen: number[] = [];
    const items = Array.from({ length: 100 }, (_, i) => i);
    await pass.each(items, (i) => (i === 99 ? undefined : 1_020 - i), async (i) => {
      most = Math.max(most, ++now);
      await new Promise((r) => setTimeout(r, 1));
      seen.push(i);
      now--;
    });
    expect(most).toBe(5);
    expect(seen.sort((a, b) => a - b)).toEqual(Array.from({ length: PASS_SHARE }, (_, i) => 99 - PASS_SHARE + i));
    expect(pass.troubled).toBe(false);
  });
  it("one that throws keeps no other from its turn", async () => {
    const pass = new Pass(1);
    const seen: number[] = [];
    await pass.each([1, 2, 3], () => 0, async (i) => {
      if (i === 1) throw new Error("storage");
      seen.push(i);
    });
    expect(seen).toEqual([2, 3]);
    expect(pass.troubled).toBe(true);
  });
  it("keeps the order of its answers", async () => {
    expect(await mapLimit([3, 1, 2], 2, async (n) => (await new Promise((r) => setTimeout(r, n)), n * 2))).toEqual([6, 2, 4]);
  });
  it("busy ones are asked less often the more there are", () => {
    expect(busyRecheckMs(1)).toBe(5 * 60_000);
    expect(busyRecheckMs(600)).toBe(20 * 60_000);
  });
  it("a list looks up a few, the longest ago first", () => {
    const at = (n: number, lookedAt: (i: number) => number, everyMs = 0) => Array.from({ length: n }, (_, item) => ({ item, lookedAt: lookedAt(item), everyMs }));
    const now = 1_000_000;
    expect(toLookUp(at(2, () => now), now)).toEqual([0, 1]);
    expect(toLookUp(at(2, (i) => now - i * 60_000, 60_000), now)).toEqual([1]);
    const many = toLookUp(at(300, (i) => i), now);
    expect(many).toEqual(Array.from({ length: LOOKED_UP }, (_, i) => i));
    // Just looked up: not again before the others had their turn.
    expect(toLookUp(at(300, () => now - 299_000), now)).toEqual([]);
  });
});
