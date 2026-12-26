import { describe, expect, it } from "vitest";
import {
  COMPUTER_AWAKE,
  COMPUTER_BUSY,
  COMPUTER_ID_RE,
  MAX_NEW_REPOS_PER_DAY,
  allowRepo,
  beforeDay,
  admitRepo,
  automationIdlePlan,
  codeEnded,
  computerSizes,
  computerView,
  newComputerId,
  nextComputerName,
  withinBudget,
  type ComputerRecord
} from "./computers";
import { BOAT_SIZES } from "./providers/boat";

describe("computers", () => {
  it("say since when a stopped computer is stopped, and nothing while it runs (HC5)", () => {
    const base: ComputerRecord = { id: "cc-1", name: "Cloud computer", createdAt: 1, state: "stopped", generation: 3, machine: "default", provider: "boat" };
    expect(computerView({ ...base, stoppedAt: 500, lastActiveAt: 400 }, undefined).stoppedAt).toBe(500);
    // Stopped before the edge recorded it: the last activity stands in.
    expect(computerView({ ...base, lastActiveAt: 400 }, undefined).stoppedAt).toBe(400);
    expect("stoppedAt" in computerView(base, undefined)).toBe(false);
    for (const state of ["ready", "starting", "stopping", "error", "deleting"] as const) {
      expect("stoppedAt" in computerView({ ...base, state, stoppedAt: 500 }, undefined)).toBe(false);
    }
  });

  it("plans an idle stop around the next automation run", () => {
    const now = 1_000_000_000;
    const min = 60_000;
    expect(automationIdlePlan(now, undefined)).toEqual({ stop: true });
    // Close: stays up, checked again after the run.
    expect(automationIdlePlan(now, now + 10 * min)).toEqual({ stop: false, checkAt: now + 15 * min });
    // Overdue (the engine is about to fire it): stays up too.
    expect(automationIdlePlan(now, now - min)).toEqual({ stop: false, checkAt: now + 5 * min });
    // Later: stops, starts 5 minutes ahead.
    expect(automationIdlePlan(now, now + 3 * 60 * min)).toEqual({ stop: true, wakeAt: now + 175 * min });
  });

  it("waits for a stream page only so long, and leaves the work running", async () => {
    expect(await withinBudget(Promise.resolve("page"), 50)).toBe("page");
    let finished = false;
    const slow = new Promise<string>((resolve) =>
      setTimeout(() => {
        finished = true;
        resolve("page");
      }, 40)
    );
    expect(await withinBudget(slow, 5)).toBe("late");
    expect(finished).toBe(false);
    expect(await slow).toBe("page");
    // A failure in time is the caller's; one after the budget is nobody's.
    await expect(withinBudget(Promise.reject(new Error("boom")), 50)).rejects.toThrow("boom");
    const lateFailure = new Promise<string>((_, reject) => setTimeout(() => reject(new Error("too late")), 20));
    expect(await withinBudget(lateFailure, 1)).toBe("late");
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(await withinBudget(Promise.resolve("now"), 0)).toBe("now");
  });

  it("admits known repositories always, and new ones up to the day's limit", () => {
    const day = 24 * 3600_000;
    let known: Readonly<Record<string, number>> = {};
    for (let i = 0; i < MAX_NEW_REPOS_PER_DAY; i++) known = admitRepo(known, `a/${i}`, day + i)!;
    expect(Object.keys(known)).toHaveLength(MAX_NEW_REPOS_PER_DAY);
    expect(admitRepo(known, "a/new", day + 100)).toBeUndefined();
    expect(admitRepo(known, "a/0", day + 100)).toBe(known);
    // The first of them is a day old: one more fits, and only one.
    const next = admitRepo(known, "a/new", 2 * day)!;
    expect(next).toMatchObject({ "a/0": day, "a/new": 2 * day });
    expect(admitRepo(next, "a/other", 2 * day)).toBeUndefined();
    // A name an object already has is a repository like any other.
    expect(admitRepo({}, "constructor", 1)).toEqual({ constructor: 1 });
    // The person's app isn't held to the day's limit.
    expect(allowRepo(next, "a/other", 2 * day)).toMatchObject({ "a/other": 2 * day, "a/0": day });
    expect(allowRepo(next, "a/0", 5 * day)).toBe(next);
    // Only so many are remembered: the oldest go.
    const many = Object.fromEntries(Array.from({ length: 500 }, (_, i) => [`b/${i}`, i]));
    const kept = admitRepo(many, "b/new", 10 * day)!;
    expect(Object.keys(kept)).toHaveLength(500);
    expect(kept).not.toHaveProperty("b/0");
  });

  it("ends a transition on its day, and at once without one", () => {
    const day = Date.parse("2027-02-28");
    expect(beforeDay("2027-02-28", day - 1)).toBe(true);
    expect(beforeDay("2027-02-28", day)).toBe(false);
    for (const none of [undefined, "", "soon"]) expect(beforeDay(none, 0)).toBe(false);
  });

  it("ends an enrollment code after its time, never one from before they had one", () => {
    expect(codeEnded(100, 100)).toBe(false);
    expect(codeEnded(100, 101)).toBe(true);
    expect(codeEnded(undefined, 101)).toBe(false);
  });

  it("names the first free slot", () => {
    expect(nextComputerName([])).toBe("Cloud computer");
    expect(nextComputerName(["Cloud computer"])).toBe("Cloud computer 2");
    expect(nextComputerName(["Cloud computer 2"])).toBe("Cloud computer");
    expect(nextComputerName(["Cloud computer", "Cloud computer 2", "Cloud computer 4"])).toBe("Cloud computer 3");
  });
  it("says what its provider can do for it", () => {
    const c: ComputerRecord = { id: "cc-1", name: "Cloud computer", createdAt: 1, state: "ready", generation: 1, machine: "large", provider: "boat", connectionId: "cx-1", sandboxId: "bx_1" };
    expect(computerView(c, { screen: true, retentionDays: 14 })).toEqual({
      id: "cc-1",
      name: "Cloud computer",
      state: "ready",
      machine: "large",
      createdAt: 1,
      sandbox: { provider: "boat", id: "bx_1" },
      provider: "boat",
      screen: true,
      stoppedDiskDays: 14
    });
    // A provider that keeps a stopped disk for good has nothing to warn of.
    expect(computerView(c, { screen: false, retentionDays: null })).not.toHaveProperty("stoppedDiskDays");
  });
  it("come in every size but the two-core one, unless that is all there is", () => {
    expect(computerSizes(BOAT_SIZES).map((size) => size.id)).toEqual(["default", "large", "xlarge"]);
    expect(computerSizes(BOAT_SIZES)[0]).toEqual({ id: "default", vcpu: 4, memoryGb: 8, rate: 1, price: "$0.036 an hour" });
    expect(computerSizes(BOAT_SIZES.slice(0, 1)).map((size) => size.id)).toEqual(["small"]);
  });
  it("makes ids the routes accept", () => {
    expect(COMPUTER_ID_RE.test(newComputerId())).toBe(true);
    expect(COMPUTER_ID_RE.test("cc-../x")).toBe(false);
  });
  it("an update runs the machine and holds other actions", () => {
    expect(COMPUTER_BUSY.has("updating")).toBe(true);
    expect(COMPUTER_AWAKE.has("updating")).toBe(true);
  });
});
