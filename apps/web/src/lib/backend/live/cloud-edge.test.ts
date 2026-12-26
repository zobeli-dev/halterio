// Cloud through the edge (no computer online): what goes to /api/edge, and how the edge's
// answers read. Mirrors crates/engine/src/cloud_client.rs.

import { describe, expect, test } from "bun:test";
import { FakeClock } from "../../protocol/testing";
import { BackendError } from "../backend";
import { EdgeCloud, NO_PROVIDERS, parseComputers, parseProviders, UNAVAILABLE_COMPUTERS } from "./cloud-edge";
import { Core } from "./core";
import { signInPage } from "./edge";
import { followSignIn } from "../../../ui/computers/provider-rules";

const ORG = "org_01ABC";
const CC = "cc-3f6c1f0e-9d2b-4c8a-8f55-0123456789ab";

interface Seen {
  url: string;
  method: string;
  headers: Record<string, string>;
  body: unknown;
}
type Reply = { status: number; body?: unknown } | Error;

function rig(replies: (req: Seen) => Reply | Promise<Reply>) {
  const seen: Seen[] = [];
  const fetch = (async (input: string, init: RequestInit = {}) => {
    const req: Seen = { url: String(input), method: init.method ?? "GET", headers: { ...(init.headers as Record<string, string>) }, body: init.body ? JSON.parse(String(init.body)) : undefined };
    seen.push(req);
    const reply = await replies(req);
    if (reply instanceof Error) throw reply;
    return new Response(reply.body === undefined ? null : JSON.stringify(reply.body), { status: reply.status, headers: { "content-type": "application/json" } });
  }) as unknown as typeof globalThis.fetch;
  const core = new Core({ fetch, clock: new FakeClock() });
  core.auth.set({ status: "signedIn", user: { id: "u", email: "u@x" }, org: { id: ORG, name: "Org" } });
  return { edge: new EdgeCloud(core), seen, core };
}

const failure = (p: Promise<unknown>) => p.then(() => undefined, (e: unknown) => e as BackendError);

describe("Cloud through the edge", () => {
  test("the list goes through the proxy with the app header, and reads as the engine's reply", async () => {
    const { edge, seen } = rig(() => ({
      status: 200,
      body: {
        computers: [{ id: CC, name: "Cloud computer", state: "stopped", machine: "default", createdAt: 5, deviceId: "cloud-1", provider: "boat", screen: true, stoppedDiskDays: 14, sandbox: { id: "x" } }, { nope: true }],
        limit: 4,
        machines: [{ id: "default", vcpu: 2, memoryGb: 4, price: "$0.08 an hour" }, { vcpu: 9 }],
        latestVersion: "0.7.0",
      },
    }));
    const list = await edge.computers("load Cloud");
    expect(seen[0]).toMatchObject({ url: `/api/edge/cloud/${ORG}/computers`, method: "GET", headers: { "x-halterio-app": "1" } });
    expect(seen[0]!.headers.authorization).toBeUndefined();
    expect(list).toEqual({
      computers: [{ id: CC, name: "Cloud computer", state: "stopped", machine: "default", createdAt: 5, deviceId: "cloud-1", error: undefined, failedAction: undefined, address: undefined, version: undefined, provider: "boat", screen: true, stoppedDiskDays: 14 }],
      limit: 4,
      machines: [{ id: "default", vcpu: 2, memoryGb: 4, price: "$0.08 an hour" }],
      latestVersion: "0.7.0",
      available: true,
    });
  });

  const NOTHING_CONNECTED = { status: 503, body: { error: "unavailable", message: "Connect a cloud provider first.", reason: "provider_not_connected" } };

  test("a read the edge can't route, or with nothing connected, is Cloud not offered", async () => {
    for (const reply of [{ status: 404, body: { error: "not_found", message: "Cloud isn't available for this account." } }, { status: 501 }, NOTHING_CONNECTED]) {
      const { edge } = rig(() => reply);
      expect(await edge.computers("load Cloud")).toEqual(UNAVAILABLE_COMPUTERS);
      const sandboxes = await edge.sandboxes("load your sandboxes");
      expect(sandboxes.available).toBe(false);
      expect(sandboxes.nothingLeft === true).toBe(reply === NOTHING_CONNECTED);
    }
  });

  test("the edge in trouble is a failure, not an account without Cloud", async () => {
    const { edge } = rig(() => ({ status: 503, body: { error: "unavailable", message: "Cloud is temporarily unavailable; try again." } }));
    expect((await failure(edge.computers("load Cloud")))?.message).toContain("temporarily unavailable");
    expect(await failure(edge.sandboxes("load your sandboxes"))).toBeInstanceOf(BackendError);
  });

  test("start, stop, update and add are POSTs to the edge's own routes", async () => {
    const { edge, seen } = rig(() => ({ status: 200, body: { id: CC, state: "starting" } }));
    await edge.computerAction("start the Cloud computer", CC, "start");
    await edge.computerAction("stop the Cloud computer", CC, "stop");
    await edge.computerAction("update the Cloud computer", CC, "update");
    await edge.addComputer("add a Cloud computer", "large");
    await edge.addComputer("add a Cloud computer");
    await edge.addComputer("add a Cloud computer", undefined, "sprites");
    expect(seen.map((s) => [s.method, s.url, s.body])).toEqual([
      ["POST", `/api/edge/cloud/${ORG}/computers/${CC}/start`, {}],
      ["POST", `/api/edge/cloud/${ORG}/computers/${CC}/stop`, {}],
      ["POST", `/api/edge/cloud/${ORG}/computers/${CC}/update`, {}],
      ["POST", `/api/edge/cloud/${ORG}/computers`, { machine: "large" }],
      ["POST", `/api/edge/cloud/${ORG}/computers`, {}],
      ["POST", `/api/edge/cloud/${ORG}/computers`, { provider: "sprites" }],
    ]);
  });

  test("a refusal reads as the edge's sentence", async () => {
    const { edge } = rig(() => ({ status: 409, body: { error: "limit", message: "You can have up to 4 Cloud computers." } }));
    expect((await failure(edge.addComputer("add a Cloud computer")))?.message).toBe("You can have up to 4 Cloud computers.");
    const gone = rig(() => ({ status: 404, body: { error: "unknown_computer" } }));
    expect((await failure(gone.edge.computerAction("start the Cloud computer", CC, "start")))?.message).toBe("This Cloud computer isn’t on your account any more.");
    const offline = rig(() => new TypeError("Failed to fetch"));
    expect((await failure(offline.edge.computers("load Cloud")))?.code).toBe("network");
    const out = rig(() => ({ status: 401, body: { error: "signed_out" } }));
    expect((await failure(out.edge.providers("load your cloud providers")))?.code).toBe("signedOut");
  });

  const PROVIDERS = {
    providers: [
      { id: "boat", name: "Boat", uses: ["computers", "sandboxes", "gpu"], connect: ["browser", "key"], about: "Linux machines.", keyUrl: "https://boat.dev/keys", billingUrl: "javascript:alert(1)" },
      { nope: true },
    ],
    connections: [
      { id: "cx-1", provider: "boat", account: "mara", kind: "key", status: "needsReconnect", connectedAt: 7, problem: " ", computers: 1, sandboxes: 2, machines: [{ id: "default", vcpu: 4, memoryGb: 8 }] },
      { id: "cx-2" },
    ],
    defaults: { computers: "cx-1" },
  };

  test("the cloud providers: only what the page knows, and only https links", async () => {
    expect(parseProviders(PROVIDERS)).toEqual({
      providers: [{ id: "boat", name: "Boat", uses: ["computers", "sandboxes"], connect: ["browser", "key"], about: "Linux machines.", keyUrl: "https://boat.dev/keys" }],
      connections: [{ id: "cx-1", provider: "boat", account: "mara", kind: "key", status: "needsReconnect", connectedAt: 7, computers: 1, sandboxes: 2, machines: [{ id: "default", vcpu: 4, memoryGb: 8 }] }],
      defaults: { computers: "cx-1" },
      available: true,
      supported: true,
    });
    // An edge that offers none: there is nothing to connect. One withdrawn stays while it is connected.
    expect(parseProviders({ providers: [], connections: [], defaults: {} })).toEqual({ ...NO_PROVIDERS, supported: true });
    expect(parseProviders({ ...PROVIDERS, providers: [] }).available).toBe(true);
    // An edge from before cloud providers has no such route: nothing is shown. Down is a failure.
    const old = rig(() => ({ status: 404, body: { error: "not_found" } }));
    expect(await old.edge.providers("load your cloud providers")).toEqual(NO_PROVIDERS);
    const down = rig(() => ({ status: 503, body: { error: "unavailable", message: "Try again." } }));
    expect(await failure(down.edge.providers("load your cloud providers"))).toBeInstanceOf(BackendError);
  });

  test("connecting with a key, defaults and disconnecting go to the edge's routes", async () => {
    const { edge, seen } = rig(() => ({ status: 200, body: PROVIDERS }));
    expect((await edge.connectProvider("connect", "boat", "boat_secret")).connections).toHaveLength(1);
    await edge.setDefaultProvider("set", "sandboxes", "cx-1");
    await edge.disconnectProvider("disconnect", "boat", false);
    await edge.disconnectProvider("disconnect", "boat", true);
    expect(seen.map((s) => [s.method, s.url, s.body])).toEqual([
      ["PUT", `/api/edge/cloud/${ORG}/providers/boat`, { key: "boat_secret" }],
      ["POST", `/api/edge/cloud/${ORG}/providers/default`, { use: "sandboxes", connectionId: "cx-1" }],
      ["DELETE", `/api/edge/cloud/${ORG}/providers/boat`, undefined],
      ["DELETE", `/api/edge/cloud/${ORG}/providers/boat?forget=1`, undefined],
    ]);
  });

  test("a refusal keeps its code and what the page needs for the next step", async () => {
    const left = rig(() => ({ status: 409, body: { error: "machines_left", message: "Halterio still has machines there.", computers: 1, sandboxes: 2 } }));
    expect((await failure(left.edge.disconnectProvider("disconnect", "boat", false)))?.refusal).toEqual({ code: "machines_left", computers: 1, sandboxes: 2 });
    const refused = rig(() => ({ status: 402, body: { error: "provider_refused", message: "Your trial has ended.", billingUrl: "https://boat.dev/billing" } }));
    expect(await failure(refused.edge.computerAction("start the Cloud computer", CC, "start"))).toMatchObject({ detail: "Your trial has ended.", refusal: { code: "provider_refused", billingUrl: "https://boat.dev/billing" } });
    // A key that is turned down is never repeated in the failure.
    const bad = rig(() => ({ status: 400, body: { error: "key_rejected", message: "Boat doesn't accept this key." } }));
    const failed = await failure(bad.edge.connectProvider("connect", "boat", "boat_secret"));
    expect(failed?.refusal?.code).toBe("key_rejected");
    expect(`${failed?.message} ${failed?.raw}`).not.toContain("boat_secret");
  });

  test("a sign-in opens an https page only, and the page never says where it returns to", async () => {
    const { edge, seen } = rig(() => ({ status: 200, body: { flowId: "f1", url: "https://boat.dev/oauth", intervalSecs: 3, expiresAt: 99 } }));
    expect(await edge.startProviderSignIn("connect", "boat")).toEqual({ flowId: "f1", url: "https://boat.dev/oauth", intervalSecs: 3, expiresAt: 99 });
    expect(seen.map((s) => [s.url, s.body])).toEqual([[`/api/edge/cloud/${ORG}/providers/boat/connect`, {}]]);
    for (const url of ["http://boat.dev/oauth", "javascript:alert(1)", undefined]) {
      const bad = rig(() => ({ status: 200, body: { flowId: "f1", url } }));
      expect((await failure(bad.edge.startProviderSignIn("connect", "boat")))?.code).toBe("unknown");
    }
    const flow = rig(() => ({ status: 200, body: { state: "failed", error: "It was turned down." } }));
    expect(await flow.edge.providerSignInState("connect", "f1")).toEqual({ state: "failed", error: "It was turned down." });
    expect(flow.seen[0]?.url).toBe(`/api/edge/cloud/${ORG}/providers/flows/f1`);
  });

  test("a sign-in goes on past an edge in trouble for a moment, and ends on a refusal", async () => {
    const follow = async (...replies: Reply[]) => {
      const { edge } = rig(() => (replies.length > 1 ? replies.shift()! : replies[0]!));
      let now = 0;
      return followSignIn({ flowId: "f1", intervalSecs: 1, expiresAt: 60_000 }, { ask: (id) => edge.providerSignInState("connect", id), wait: async (ms) => void (now += ms), now: () => now, aborted: () => false });
    };
    const pending = { status: 200, body: { state: "pending" } };
    const connected = { status: 200, body: { state: "connected" } };
    const trouble = [503, 500, 502, 429].map((status) => ({ status, body: { error: "unavailable", message: "Cloud is temporarily unavailable; try again." } }));
    expect(await follow(pending, ...trouble, pending, connected)).toEqual({ connected: true });
    expect(await follow(pending, { status: 403, body: { error: "forbidden", message: "Only a person manages cloud providers." } }, connected)).toMatchObject({ connected: false });
  });

  test("a page on this computer opens only where the web app runs on it too", () => {
    const fake = "http://127.0.0.1:8787/dev/cloud/fake-oauth?state=s";
    expect(signInPage(fake, "localhost")).toBe(fake);
    expect(signInPage(fake, "app.halterio.com")).toBeUndefined();
    expect(signInPage("http://boat.dev/oauth", "localhost")).toBeUndefined();
    expect(signInPage("javascript:alert(1)", "localhost")).toBeUndefined();
    expect(signInPage("https://boat.dev/oauth", "app.halterio.com")).toBe("https://boat.dev/oauth");
  });

  test("signed out, nothing is asked", async () => {
    const { edge, seen, core } = rig(() => ({ status: 200, body: {} }));
    core.auth.set({ status: "signedOut", signInAvailable: true });
    expect((await failure(edge.computers("load Cloud")))?.code).toBe("signedOut");
    expect(seen).toEqual([]);
  });
});

describe("edge replies as the engine's types", () => {
  test("a list with no rows is still a list", () => {
    expect(parseComputers({})).toEqual({ computers: [], limit: 0, machines: [], available: true });
  });
});

describe("Cloud sandboxes through the edge", () => {
  const SB = "sb-5b0f3a2c-9d2b-4c8a-8f55-0123456789ab";

  test("the account's list reads the edge's views", async () => {
    const { edge, seen } = rig(() => ({
      status: 200,
      body: {
        sandboxes: [
          { id: SB, sessionId: "chat-1", sessionTitle: "Fix CI", hostDeviceId: "mac-1", hostName: "Studio", state: "ready", provider: "boat", machine: "large", size: { id: "large", vcpu: 8, memoryGb: 16 }, createdAt: 1, seconds: 5400, run: { id: "r-1", command: "cargo test", startedAt: 9 }, ports: [{ port: 3000, url: "https://x.on.boat.dev" }] },
          { nope: true },
        ],
        limit: 16,
        running: 1,
        machines: [{ id: "small", vcpu: 2, memoryGb: 4 }],
        gpu: false,
      },
    }));
    const list = await edge.sandboxes("load your sandboxes");
    expect(seen[0]).toMatchObject({ url: `/api/edge/cloud/${ORG}/sandboxes`, method: "GET" });
    expect(list.available).toBe(true);
    expect(list.limit).toBe(16);
    expect(list.running).toBe(1);
    expect(list.sandboxes).toHaveLength(1);
    expect(list.sandboxes[0]).toMatchObject({ id: SB, sessionTitle: "Fix CI", hostName: "Studio", state: "ready", provider: "boat", seconds: 5400, size: { vcpu: 8, memoryGb: 16 }, run: { command: "cargo test" } });
  });

  test("an edge without the route shows nothing rather than an error", async () => {
    const { edge } = rig(() => ({ status: 404, body: { error: "not_found", message: "Not found." } }));
    expect((await edge.sandboxes("load your sandboxes")).available).toBe(false);
  });

  test("start, stop and delete go to their routes; deleting one that is gone is fine", async () => {
    const { edge, seen } = rig((req) => (req.method === "DELETE" ? { status: 404, body: { error: "unknown_sandbox", message: "No such sandbox." } } : { status: 200, body: {} }));
    await edge.sandboxAction("start the sandbox", SB, "start");
    await edge.sandboxAction("stop the sandbox", SB, "stop");
    await edge.deleteSandbox("delete the sandbox", SB);
    expect(seen.map((s) => `${s.method} ${s.url}`)).toEqual([`POST /api/edge/cloud/${ORG}/sandboxes/${SB}/start`, `POST /api/edge/cloud/${ORG}/sandboxes/${SB}/stop`, `DELETE /api/edge/cloud/${ORG}/sandboxes/${SB}`]);
  });

  const USE = { maxRunning: 6, warnAt: 2, computerIdleMinutes: null, sandboxIdleMinutes: 15, deleteStoppedDays: 7 };
  const WARNING = "3 machines are running in your Boat account. Boat bills you for each one.";

  test("how agents use Cloud comes with either list; an edge from before it, or without Cloud, clears it", async () => {
    let status = 200;
    let use: unknown = { ...USE, running: 3, warning: WARNING, note: "Boat deletes a stopped machine after 14 days." };
    const { edge, core } = rig(() => ({ status, body: { sandboxes: [], computers: [], limit: 1000, use } }));
    await edge.sandboxes("load your sandboxes");
    expect(core.cloudUse.get()).toEqual({ ...USE, running: 3, warning: WARNING, note: "Boat deletes a stopped machine after 14 days." });
    use = undefined;
    await edge.computers("load Cloud");
    expect(core.cloudUse.get()).toBeUndefined();
    // A field it leaves out is the default; words where a number belongs aren't one.
    use = { warnAt: null, maxRunning: "many" };
    await edge.computers("load Cloud");
    expect(core.cloudUse.get()).toEqual({ maxRunning: null, warnAt: null, computerIdleMinutes: 30, sandboxIdleMinutes: 15, deleteStoppedDays: 7, running: 0 });
    status = 500;
    await failure(edge.computers("load Cloud"));
    expect(core.cloudUse.get()?.warnAt).toBeNull();
    [status, use] = [404, undefined];
    await edge.computers("load Cloud");
    expect(core.cloudUse.get()).toBeUndefined();
  });

  test("a change sends only what changed, then asks how many run; a refusal keeps the setting", async () => {
    let saved = USE;
    const { edge, seen, core } = rig((req) => {
      if (req.method !== "PUT") return { status: 200, body: { computers: [], limit: 1000, use: { ...saved, running: 3 } } };
      if ((req.body as { maxRunning?: number }).maxRunning === 0) return { status: 400, body: { error: "bad_request", message: "The most machines at once must be from 1 to 1000." } };
      saved = { ...saved, ...(req.body as object) };
      return { status: 200, body: saved };
    });
    await edge.setUse("change how agents use Cloud", { warnAt: null as unknown as number });
    expect(seen.map((s) => [s.method, s.url, s.body])).toEqual([
      ["PUT", `/api/edge/cloud/${ORG}/use`, { warnAt: null }],
      ["GET", `/api/edge/cloud/${ORG}/computers`, undefined],
    ]);
    expect(core.cloudUse.get()).toEqual({ ...USE, warnAt: null, running: 3 });
    expect((await failure(edge.setUse("change how agents use Cloud", { maxRunning: 0 })))?.message).toContain("must be from 1 to 1000");
    expect(core.cloudUse.get()?.maxRunning).toBe(6);
  });

  test("a list asked for before a change was kept doesn't put the old number back", async () => {
    let saved = USE;
    let release: (() => void) | undefined;
    const { edge, core } = rig((req) => {
      if (req.method === "PUT") {
        saved = { ...saved, ...(req.body as object) };
        return { status: 200, body: saved };
      }
      const reply = { status: 200, body: { sandboxes: [], computers: [], limit: 1000, use: { ...saved, running: 3 } } };
      return req.url.endsWith("/sandboxes") ? new Promise((done) => (release = () => done(reply))) : reply;
    });
    const early = edge.sandboxes("load your sandboxes");
    while (!release) await new Promise((r) => setTimeout(r, 1));
    await edge.setUse("change how agents use Cloud", { maxRunning: 12 });
    release();
    await early;
    expect(core.cloudUse.get()?.maxRunning).toBe(12);
  });

  test("the person's own maximum names the page the web has it on", async () => {
    const message = "Agents may run 4 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, on the Cloud page of Settings.";
    const { edge } = rig(() => ({ status: 409, body: { error: "sandbox_limit", code: "agent_maximum", message, maximum: 4 } }));
    const e = await failure(edge.sandboxAction("start the sandbox", SB, "start"));
    expect(e?.message).toContain("How agents use Cloud, on the Computers page.");
  });

  test("the limit reads as the edge's sentence", async () => {
    const { edge } = rig(() => ({ status: 409, body: { error: "sandbox_limit", message: "You can run 16 sandboxes at once. Stop one to start another.", limit: 16, running: [] } }));
    const e = await failure(edge.sandboxAction("start the sandbox", SB, "start"));
    expect(e?.message).toContain("You can run 16 sandboxes at once.");
  });
});
