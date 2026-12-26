// Where Cloud desktop and Cloud browser are offered, and the demo's screen fixtures.

import { describe, expect, test } from "bun:test";
import { DEMO_STREAM_URL } from "../../../lib/backend/apis/screen";
import { BackendError } from "../../../lib/backend/backend";
import { createDemoBackend } from "../../../lib/backend/demo";
import { CLOUD, MAC, S } from "../../../lib/backend/demo/data";
import type { CloudComputer } from "../../../lib/model/types";
import type { SessionView } from "../../../lib/model/view";
import { contextKey } from "../context";
import { launcherEntries } from "../registry";
import type { SurfaceContext } from "../types";
import { cloudScreenAvailability } from "./index";

const CC: CloudComputer = { id: "cc-1", name: "Cloud computer", state: "ready", machine: "large", createdAt: 0, deviceId: CLOUD };

function session(cloudComputer: CloudComputer | null | undefined, loaded = true): SurfaceContext {
  const backend = createDemoBackend({ speed: 0 });
  const ws = backend.workspace.get();
  backend.dispose();
  const view = ws.byId.get(S.bench) as SessionView;
  return { kind: "session", key: contextKey({ chatId: S.bench }), chatId: S.bench, session: loaded ? view : undefined, project: undefined, deviceId: view.deviceId, device: ws.deviceById.get(view.deviceId), cloudComputer };
}

const computer = (cloudComputer: CloudComputer | null | undefined, deviceId = CLOUD): SurfaceContext => ({ kind: "computer", key: contextKey({ computer: deviceId }), deviceId, device: undefined, cloudComputer });
const offered = (context: SurfaceContext) => launcherEntries(context).filter((e) => e.surface.id.startsWith("cloud")).map((e) => `${e.surface.label}: ${e.availability.state}`);

describe("availability", () => {
  test("a session on a Cloud computer offers both, in the desktop's order", () => {
    expect(offered(session(CC))).toEqual(["Cloud desktop: available", "Cloud browser: available"]);
  });

  test("any other session doesn't list them", () => {
    expect(offered(session(null))).toEqual([]);
    expect(offered(session(null, false))).toEqual([]);
  });

  test("until the list is known, a restored tab stays: the surface says what it finds", () => {
    // The list loading, or failed before it arrived, whichever of it and the session's row comes first.
    expect(cloudScreenAvailability(session(undefined))).toEqual({ state: "available" });
    expect(cloudScreenAvailability(session(undefined, false))).toEqual({ state: "available" });
    expect(cloudScreenAvailability(computer(undefined))).toEqual({ state: "available" });
  });

  test("the Computers page's pane offers them for a Cloud computer only", () => {
    expect(offered(computer(CC))).toEqual(["Cloud desktop: available", "Cloud browser: available"]);
    expect(offered(computer(null, MAC))).toEqual([]);
  });

  test("a stopped Cloud computer is still offered: the tab says it is stopped and offers Start", () => {
    expect(cloudScreenAvailability(session({ ...CC, state: "stopped" }))).toEqual({ state: "available" });
  });
});

describe("the demo's screen", () => {
  test("its Cloud computer plays a placeholder page; the browser's first ask is pending", async () => {
    const backend = createDemoBackend({ speed: 0 });
    const list = await backend.screen.refresh();
    const cc = list.find((c) => c.deviceId === CLOUD);
    expect(cc?.state).toBe("ready");
    expect(await backend.screen.page(cc!.id, "desktop", "dark")).toMatchObject({ kind: "page", url: DEMO_STREAM_URL });
    expect(await backend.screen.page(cc!.id, "browser", "dark")).toEqual({ kind: "pending" });
    expect(await backend.screen.page(cc!.id, "browser", "dark")).toMatchObject({ kind: "page" });
    backend.dispose();
  });

  test("stopped on the Computers page, it refuses a page as the edge does; Start brings it back", async () => {
    const backend = createDemoBackend({ speed: 0 });
    const cc = (await backend.screen.refresh()).find((c) => c.deviceId === CLOUD)!;
    await backend.cloud.stopComputer(cc.id);
    expect((await backend.screen.refresh()).find((c) => c.id === cc.id)?.state).toBe("stopped");
    const refused = (await backend.screen.page(cc.id, "desktop", "dark").catch((e: unknown) => e)) as BackendError;
    expect(refused.raw).toContain("not_ready");
    await backend.screen.start(cc.id);
    expect((await backend.screen.refresh()).find((c) => c.id === cc.id)?.state).toBe("ready");
    backend.dispose();
  });

  test("?demoFail= reaches it, and nothing online doesn't stop it", async () => {
    const failing = createDemoBackend({ speed: 0, fail: ["screen"] });
    const cc = (await failing.screen.refresh())[0]!;
    await expect(failing.screen.page(cc.id, "desktop", "dark")).rejects.toThrow("Couldn’t show the Cloud computer’s desktop. The Cloud computer’s host couldn’t prepare the stream.");
    failing.dispose();
    const stuck = createDemoBackend({ speed: 0, fail: ["browserStuck"] });
    expect(await stuck.screen.page(cc.id, "browser", "dark")).toEqual({ kind: "pending" });
    expect(await stuck.screen.page(cc.id, "browser", "dark")).toEqual({ kind: "pending" });
    stuck.dispose();
    const none = createDemoBackend({ speed: 0, conn: "none" });
    expect(await none.screen.page(cc.id, "desktop", "dark")).toMatchObject({ kind: "page" });
    none.dispose();
  });
});
