import { describe, expect, test } from "bun:test";
import type { CloudComputer, CloudConnection, MachineSize } from "../../lib/model/types";
import {
  addState,
  computerActions,
  computerBusy,
  computerError,
  computerFacts,
  computerStateLabel,
  computerStateTone,
  platformIcon,
  platformLabel,
  sizeLabel,
  stoppedDiskNotice,
} from "./cloud-rules";

const SIZES: MachineSize[] = [
  { id: "default", vcpu: 4, memoryGb: 8 },
  { id: "large", vcpu: 8, memoryGb: 16 },
  { id: "xlarge", vcpu: 16, memoryGb: 32 },
];
const computer = (over: Partial<CloudComputer> = {}): CloudComputer => ({ id: "cc-1", name: "Cloud computer", state: "ready", machine: "default", createdAt: 0, version: "0.5.0", deviceId: "cloud-cc-1", ...over });

describe("Cloud computer states", () => {
  test("every state has the desktop's label", () => {
    expect(["provisioning", "starting", "updating", "stopping", "deleting", "stopped", "ready", "error", "weird"].map(computerStateLabel)).toEqual([
      "Setting up…",
      "Starting…",
      "Updating Halterio…",
      "Stopping…",
      "Deleting…",
      "Stopped",
      "Running",
      "Needs attention",
      "Unknown",
    ]);
  });

  test("busy states and tones", () => {
    expect(["provisioning", "starting", "updating", "stopping", "deleting"].every(computerBusy)).toBe(true);
    expect(["ready", "stopped", "error", "weird"].some(computerBusy)).toBe(false);
    expect(computerStateTone("ready")).toBe("success");
    expect(computerStateTone("error")).toBe("danger");
    expect(computerStateTone("starting")).toBe("warning");
    expect(computerStateTone("stopped")).toBe("neutral");
  });

  test("a step in flight offers nothing, not even Delete", () => {
    for (const state of ["provisioning", "starting", "updating", "stopping", "deleting"]) {
      expect(computerActions(computer({ state }), { paired: true, latestVersion: "0.5.0" })).toEqual({ actions: [] });
    }
  });

  test("running and paired on the latest release: Stop and Delete, no main action", () => {
    expect(computerActions(computer(), { paired: true, latestVersion: "0.5.0" })).toEqual({ actions: ["stop", "delete"], main: undefined });
  });

  test("running but not paired: Connect is the main action", () => {
    expect(computerActions(computer(), { paired: false, latestVersion: "0.5.0" })).toEqual({ actions: ["connect", "stop", "delete"], main: "connect" });
  });

  test("running behind the latest release: Update, main unless Connect is", () => {
    expect(computerActions(computer({ version: "0.4.2" }), { paired: true, latestVersion: "0.5.0" })).toEqual({ actions: ["update", "stop", "delete"], main: "update" });
    expect(computerActions(computer({ version: "0.4.2" }), { paired: false, latestVersion: "0.5.0" })).toEqual({ actions: ["connect", "update", "stop", "delete"], main: "connect" });
    // An unknown version counts as behind; an unknown latest offers nothing.
    expect(computerActions(computer({ version: undefined }), { paired: true, latestVersion: "0.5.0" }).actions).toContain("update");
    expect(computerActions(computer({ version: "0.4.2" }), { paired: true }).actions).not.toContain("update");
    // A pre-release is behind its release.
    expect(computerActions(computer({ version: "0.5.0-rc.1" }), { paired: true, latestVersion: "0.5.0" }).main).toBe("update");
  });

  test("stopped: Start is the main action, and Update is not offered", () => {
    expect(computerActions(computer({ state: "stopped", version: "0.4.2" }), { paired: true, latestVersion: "0.5.0" })).toEqual({ actions: ["start", "delete"], main: "start" });
  });

  test("failed: Start again, unless deleting is what failed", () => {
    expect(computerActions(computer({ state: "error", failedAction: "start" }), { paired: false })).toEqual({ actions: ["start", "delete"], main: "start" });
    expect(computerActions(computer({ state: "error", failedAction: "delete" }), { paired: false })).toEqual({ actions: ["start", "delete"], main: "delete" });
  });

  test("the error sentence names the failed step, then the reason", () => {
    expect(computerError(computer())).toBeUndefined();
    expect(computerError(computer({ state: "error", failedAction: "start", error: "The machine didn't start in time." }))).toBe("Couldn’t start this Cloud computer. The machine didn’t start in time.");
    expect(computerError(computer({ state: "error", failedAction: "update" }))).toBe("Couldn’t update this Cloud computer.");
    expect(computerError(computer({ state: "error", error: "Sandbox failed to start" }))).toBe("Sandbox failed to start.");
    expect(computerError(computer({ state: "error", failedAction: "resize", error: " " }))).toBe("Something went wrong with this Cloud computer.");
    expect(computerError(computer({ state: "error", failedAction: "enable", error: "Out of capacity" }))).toBe("Couldn’t set up this Cloud computer. Out of capacity.");
  });

  test("facts under the name", () => {
    expect(computerFacts(computer({ machine: "large", version: "0.4.2" }), { paired: true, homeName: "Mara’s MacBook Pro", latestVersion: "0.5.0", machines: SIZES })).toEqual([
      "Connected through Mara’s MacBook Pro",
      "Halterio 0.4.2",
      "0.5.0 available",
      "8 cores, 16 GB",
    ]);
    expect(computerFacts(computer(), { paired: false, homeName: "studio", latestVersion: "0.5.0", machines: SIZES })).toEqual(["Not connected to studio", "Halterio 0.5.0", "4 cores, 8 GB"]);
    expect(computerFacts(computer({ state: "stopped", machine: "huge" }), { paired: false, machines: SIZES })).toEqual(["Halterio 0.5.0", "huge computer"]);
    expect(computerFacts(computer({ state: "starting" }), { paired: true, latestVersion: "0.6.0", machines: SIZES })).toEqual(["4 cores, 8 GB"]);
    expect(computerFacts(computer({ state: "starting" }), { paired: true, machines: SIZES, provider: "Boat" })).toEqual(["4 cores, 8 GB", "Boat"]);
  });
});

describe("adding a Cloud computer", () => {
  const list = (count: number, limit = 4) => ({ computers: Array.from({ length: count }, (_, i) => computer({ id: `cc-${i}` })), limit, machines: SIZES });
  const connection = (over: Partial<CloudConnection> = {}): CloudConnection => ({ id: "cx-1", provider: "boat", account: "", kind: "key", status: "connected", connectedAt: 0, computers: 0, sandboxes: 0, machines: [SIZES[1]!, SIZES[0]!], ...over });

  test("room left: how many are in use, and the sizes the chosen provider has, smallest first", () => {
    const s = addState(list(1), { connection: connection(), able: ["Boat"] });
    expect(s.canAdd).toBe(true);
    expect(s.note).toEndWith("1 of 4 in use.");
    expect(s.sizes.map((m) => m.id)).toEqual(["default", "large"]);
    // The provider's two-core size is for sandboxes: the edge refuses it for a computer, unless there is no other.
    const small: MachineSize = { id: "small", vcpu: 2, memoryGb: 4 };
    expect(addState(list(1), { connection: connection({ machines: [small, ...SIZES] }), able: [] }).sizes).toEqual(SIZES);
    expect(addState(list(1), { connection: connection({ machines: [small] }), able: [] }).sizes).toEqual([small]);
    // A connection that names no sizes, or an edge from before providers: the list's.
    expect(addState(list(1), { connection: connection({ machines: [] }), able: [] }).sizes).toHaveLength(3);
    expect(addState(list(1))).toMatchObject({ canAdd: true, sizes: SIZES });
  });

  test("all in use", () => {
    expect(addState(list(4))).toEqual({ title: "4 of 4 Cloud computers", note: "You can have 4 Cloud computers. Delete one to add another.", canAdd: false, sizes: [] });
    expect(addState(list(5)).canAdd).toBe(false);
  });

  test("no limit: a plain count, and always room", () => {
    expect(addState(list(5, 1000), undefined, false)).toMatchObject({ title: "Add a Cloud computer", canAdd: true });
    expect(addState(list(5, 4), undefined, false).note).toEndWith("on it once. You have 5.");
    expect(addState(list(0, 4), undefined, false).note).toEndWith("on it once.");
    // Through an engine that drops the edge's `use`, before the sandboxes' answer brings it.
    expect(addState(list(1, 1000)).note).toEndWith("You have 1.");
  });

  test("nothing connected that can have one: says which to connect", () => {
    expect(addState(list(0), { able: ["Boat", "Fly.io Sprites", "Freestyle"] })).toMatchObject({ note: "Connect Boat, Fly.io Sprites or Freestyle above to add one.", canAdd: false });
    expect(addState(list(1), { able: [] })).toMatchObject({ note: "New Cloud computers aren’t available for this account yet.", canAdd: false });
    expect(addState(list(0), { connection: connection({ status: "needsReconnect" }), able: ["Boat"] })).toMatchObject({ note: "Reconnect your cloud provider above to add one.", canAdd: false });
  });

  test("size labels", () => {
    expect(sizeLabel(SIZES[1]!)).toBe("8 cores, 16 GB");
  });
});

describe("devices", () => {
  test("platform names and glyphs", () => {
    expect(platformLabel("macos")).toBe("macOS");
    expect(platformLabel("Linux")).toBe("Linux");
    expect(platformLabel("freebsd")).toBe("freebsd");
    expect(platformIcon("macos", false)).toBe("laptop");
    expect(platformIcon("linux", false)).toBe("monitor");
    expect(platformIcon("ios", false)).toBe("smartphone");
    expect(platformIcon("linux", true)).toBe("cloud");
  });
});

describe("a stopped Cloud computer's disk (HC5)", () => {
  const DAY = 86_400_000;
  const at = (days: number) => 1_000 + days * DAY + DAY / 2;
  const stopped = { state: "stopped", stoppedAt: 1_000, stoppedDiskDays: 14 };

  test("is said from day 7, as a warning from day 11", () => {
    expect(stoppedDiskNotice(stopped, at(6))).toBeUndefined();
    expect(stoppedDiskNotice(stopped, at(7))).toEqual({ text: "Stopped 7 days ago. Its disk is deleted after 14 days. Start it to keep it.", warning: false });
    expect(stoppedDiskNotice(stopped, at(10))?.warning).toBe(false);
    expect(stoppedDiskNotice(stopped, at(11))).toEqual({ text: "Stopped 11 days ago. Its disk is deleted after 14 days. Start it to keep it.", warning: true });
    expect(stoppedDiskNotice(stopped, at(20))?.warning).toBe(true);
  });

  test("says nothing while it runs or fails, or when the edge didn't say when it stopped", () => {
    for (const state of ["ready", "starting", "stopping", "error"]) expect(stoppedDiskNotice({ ...stopped, state }, at(12))).toBeUndefined();
    expect(stoppedDiskNotice({ state: "stopped", stoppedDiskDays: 14 }, at(30))).toBeUndefined();
    // A provider that keeps a stopped disk.
    expect(stoppedDiskNotice({ state: "stopped", stoppedAt: 1_000 }, at(30))).toBeUndefined();
    // A clock behind the edge's never reads as negative days.
    expect(stoppedDiskNotice(stopped, 0)).toBeUndefined();
  });
});
