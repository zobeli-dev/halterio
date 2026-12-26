import { describe, expect, test } from "bun:test";
import type { BackendError } from "../backend";
import { createDemoBackend } from "./index";

const listed = async (b: ReturnType<typeof createDemoBackend>) => {
  b.sandbox.list.subscribe(() => {});
  for (let i = 0; i < 200 && b.sandbox.list.get().status !== "ready"; i++) await new Promise((r) => setTimeout(r, 2));
  return b.sandbox.list.get().data!;
};

describe("the demo's use of Cloud", () => {
  test("counts what runs, and warns from the person's number on", async () => {
    const b = createDemoBackend({ speed: 0, sandbox: "busy" });
    await listed(b);
    expect(b.cloud.use.get()).toMatchObject({ running: 9, warning: "9 machines are running in your Boat account. Boat bills you for each one." });
    await b.cloud.setUse({ warnAt: 10 });
    expect(b.cloud.use.get()?.warning).toBeUndefined();
    await b.cloud.setUse({ warnAt: 9 });
    await b.cloud.stopComputer("cc-5e2f8a10");
    expect(b.cloud.use.get()).toMatchObject({ running: 8 });
    expect(b.cloud.use.get()?.warning).toBeUndefined();
    b.dispose();
  });

  test("at the person's maximum another start is refused; a Cloud computer isn't", async () => {
    const b = createDemoBackend({ speed: 0, use: "max" });
    const list = await listed(b);
    expect(list).toMatchObject({ limit: 3, running: 3 });
    const stopped = list.sandboxes.find((s) => s.state === "stopped")!;
    const refused = await b.sandbox.start(stopped.id).then(() => undefined, (e: unknown) => e as BackendError);
    expect(refused?.refusal?.code).toBe("sandbox_limit");
    expect(refused?.message).toContain("Agents may run 3 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, on the Computers page.");
    await b.cloud.addComputer();
    await b.cloud.setUse({ maxRunning: null });
    await b.sandbox.start(stopped.id);
    b.dispose();
  });

  test("says what a provider does whatever is set", async () => {
    const b = createDemoBackend({ speed: 0 });
    await listed(b);
    expect(b.cloud.use.get()?.note).toBeUndefined();
    await b.cloud.setUse({ deleteStoppedDays: null });
    expect(b.cloud.use.get()?.note).toBe("Boat deletes a stopped machine after 14 days.");
    b.dispose();
    const never = createDemoBackend({ speed: 0, use: "never" });
    expect(never.cloud.use.get()?.note).toStartWith("Your Boat account stops every machine after a while.");
    never.dispose();
  });

  test("an edge from before the setting keeps its limits", async () => {
    const b = createDemoBackend({ speed: 0, use: "old" });
    expect(await listed(b)).toMatchObject({ limit: 16, sessionLimit: 8 });
    expect(b.cloud.use.get()).toBeUndefined();
    for (let i = 0; i < 3; i++) await b.cloud.addComputer();
    await expect(b.cloud.addComputer()).rejects.toThrow("You can have up to 4 Cloud computers. Delete one to add another.");
    b.dispose();
  });
});
