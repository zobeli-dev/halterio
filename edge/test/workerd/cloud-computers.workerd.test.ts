import { env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { proofMessage } from "../../src/account-devices";
import { approvalMessage, lockMessage } from "../../src/account-lock";
import { runnerTokenMessage } from "../../src/cloud/crypto";
import { ensureLedgerTables, listSandboxes } from "../../src/cloud/ledger";
import { MAX_NEW_REPOS_PER_DAY } from "../../src/cloud/computers";
import { cloudAccountName } from "../../src/cloud/policy";
import type { Env } from "../../src/env";
import {
  boatControl,
  boatState,
  call,
  connectBoat,
  BOAT_USE,
  enableCloud,
  enroll,
  fakeHostKey,
  newUser,
  requestToken,
  runnerKey,
  runnerToken,
  setUse,
  userBearer,
  type TestUser
} from "./cloud-helpers";

const b64url = (bytes: ArrayBuffer | Uint8Array): string => {
  const raw = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let text = "";
  for (const b of raw) text += String.fromCharCode(b);
  return btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};

/** Publish a device of `kind` to `u`'s account directory, as its app does;
 * returns its Direct Link key. */
const publishDevice = async (u: TestUser, deviceId: string, kind: "computer" | "phone"): Promise<string> => {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
  const signingKey = b64url((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer);
  const publicKey = b64url(crypto.getRandomValues(new Uint8Array(32)));
  const message = proofMessage(u.userId, { deviceId, kind, publicKey, signingKey });
  const proof = b64url(await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, new TextEncoder().encode(message)));
  const res = await call("POST", "/account/devices", userBearer(u), { deviceId, kind, name: deviceId, platform: "macos", publicKey, signingKey, proof });
  expect(res.status, await res.clone().text()).toBe(200);
  return publicKey;
};

interface Computer {
  id: string;
  name: string;
  state: string;
  machine: string;
  error?: string;
  sandbox?: { provider: string; id: string };
  address?: string;
  deviceId?: string;
  version?: string;
  failedAction?: string;
  stoppedAt?: number;
  provider?: string;
  screen?: boolean;
  stoppedDiskDays?: number;
}
interface Computers {
  computers: Computer[];
  limit: number;
  machines: { id: string; vcpu: number; memoryGb: number; rate: number }[];
  latestVersion?: string;
}

const list = async (u: TestUser) => (await (await call("GET", `/cloud/${u.orgId}/computers`, userBearer(u))).json()) as Computers;
const add = (u: TestUser, body?: unknown) => call("POST", `/cloud/${u.orgId}/computers`, userBearer(u), body);
const act = (u: TestUser, id: string, action: "start" | "stop" | "update") =>
  call("POST", `/cloud/${u.orgId}/computers/${id}/${action}`, userBearer(u));
const remove = (u: TestUser, id: string) => call("DELETE", `/cloud/${u.orgId}/computers/${id}`, userBearer(u));

const waitFor = async (u: TestUser, id: string, state: string, timeout = 15_000) => {
  await expect
    .poll(async () => (await list(u)).computers.find((c) => c.id === id)?.state ?? "gone", { timeout, interval: 50 })
    .toBe(state);
  return (await list(u)).computers.find((c) => c.id === id);
};

const account = (u: TestUser) => env.CLOUD_ACCOUNTS!.get(env.CLOUD_ACCOUNTS!.idFromName(cloudAccountName(u.orgId, u.userId)));

describe("Cloud computers", () => {
  it("start with the person's own sign-ins at the provider, unless they turned that off", async () => {
    const u = newUser("ccsign");
    await connectBoat(u);
    const noEnvOf = async (id: string) => {
      await waitFor(u, id, "ready");
      const create = (await boatState()).calls.find((c) => c.method === "POST" && c.path === "/sandboxes" && c.headers["idempotency-key"]?.startsWith(id));
      return create!.body!.noEnv;
    };
    const given = (await (await add(u)).json()) as Computer & { signIns?: boolean };
    expect(given.signIns).toBe(true);
    expect(await noEnvOf(given.id)).toBe(false);
    expect(await setUse(u, { providerSignIns: false })).toMatchObject({ providerSignIns: false });
    const bare = (await (await add(u)).json()) as Computer & { signIns?: boolean };
    expect(bare.signIns).toBeUndefined();
    expect(await noEnvOf(bare.id)).toBe(true);
    // Where the apps send them to sign in.
    const { providers } = (await (await call("GET", `/cloud/${u.orgId}/providers`, userBearer(u))).json()) as { providers: { id: string; agentsUrl?: string }[] };
    expect(providers.filter((p) => p.agentsUrl).map((p) => p.id)).toEqual(["boat"]);
  });

  it("need a connected cloud provider, which says how big they can be; its screen, pairing and Direct Link", async () => {
    const u = newUser("cc");
    // Nothing connected and nothing made: as a server without Cloud, so
    // released apps hide it.
    const hidden = await call("GET", `/cloud/${u.orgId}/computers`, userBearer(u));
    expect(hidden.status).toBe(503);
    expect(((await hidden.json()) as { error: string }).error).toBe("unavailable");
    const refused = await add(u);
    expect(refused.status).toBe(402);
    expect(await refused.json()).toEqual({ error: "provider_not_connected", message: "Connect a cloud provider to use Cloud." });

    await connectBoat(u);
    expect(await list(u)).toEqual({
      computers: [],
      limit: 1000,
      use: BOAT_USE,
      machines: [
        { id: "default", vcpu: 4, memoryGb: 8, rate: 1, price: "$0.036 an hour" },
        { id: "large", vcpu: 8, memoryGb: 16, rate: 1, price: "$0.072 an hour" },
        { id: "xlarge", vcpu: 16, memoryGb: 32, rate: 1, price: "$0.20 an hour" }
      ]
    });
    const tooSmall = await add(u, { machine: "small" });
    expect(tooSmall.status).toBe(409);
    expect(await tooSmall.json()).toEqual({
      error: "machine_unavailable",
      message: "Your Boat account has no machine of that size for this. It can make: 4 cores, 8 GB; 8 cores, 16 GB; 16 cores, 32 GB."
    });
    const first = await add(u);
    expect(first.status, await first.clone().text()).toBe(200);
    const created = (await first.json()) as Computer;
    expect(created).toMatchObject({ name: "Cloud computer", state: "provisioning", machine: "default", provider: "boat", screen: true, stoppedDiskDays: 14 });
    const ready = await waitFor(u, created.id, "ready");
    expect(ready?.sandbox?.provider).toBe("boat");

    // Made in the person's own Boat account, named and labelled as
    // Halterio's, with nothing of either account in it.
    const sandboxId = ready!.sandbox!.id;
    const fake = await boatState();
    const machine = fake.sandboxes.find((s) => s.id === sandboxId)!;
    expect(machine).toMatchObject({ account: u.userId, env: {}, labels: { halterio: "computer", "halterio-id": created.id } });
    expect(machine.name).toMatch(/^halterio-cc-/);
    // Its Direct Link port is published (no token: Noise is the gate) and
    // Halterio installed from this edge's releases before it reads ready.
    const ofMachine = fake.calls.filter((c) => c.sandboxId === sandboxId);
    expect(ofMachine.find((c) => c.path.endsWith("/host"))?.body).toMatchObject({ port: 28655, public: true, localhost: true });
    const install = ofMachine.find((c) => c.path.endsWith("/commands"))?.body?.command as string;
    expect(install).toContain("HALTERIO_RELEASES_URL='https://edge.test'");
    expect(install).toContain("HALTERIO_DEVICE_NAME='Cloud computer'");
    expect(ready!.address).toBe(`wss://${sandboxId}-28655.on.boat.test`);

    // Pairing: a one-time offer for the owner's app, and where to dial.
    const pair = await call("POST", `/cloud/${u.orgId}/computers/${created.id}/pair`, userBearer(u), { name: "Daniel's MacBook" });
    expect(pair.status).toBe(400);
    const paired = await call("POST", `/cloud/${u.orgId}/computers/${created.id}/pair`, userBearer(u), { name: "Daniels MacBook" });
    expect(paired.status, await paired.clone().text()).toBe(200);
    expect(await paired.json()).toEqual({
      link: `halterio://pair?v=1&d=dev-${sandboxId}&k=${fakeHostKey(sandboxId)}&s=secret`,
      address: `wss://${sandboxId}-28655.on.boat.test`,
      name: "Cloud computer"
    });
    const pairRun = (await boatState()).calls.filter((c) => c.sandboxId === sandboxId && c.path.endsWith("/commands")).at(-1);
    expect(pairRun?.body?.command).toContain("HALTERIO_CONTROLLER_NAME='Daniels MacBook'");
    expect((await list(u)).computers[0]!.deviceId).toBe(`dev-${sandboxId}`);
    // Its id and key, as the machine reported them first, are in the account
    // device directory and pinned there (D-06).
    const directory = async () =>
      ((await (await call("GET", "/account/devices", userBearer(u))).json()) as { devices: { deviceId: string; kind: string; publicKey: string; revokedAt?: number }[] }).devices;
    expect(await directory()).toMatchObject([{ deviceId: `dev-${sandboxId}`, kind: "cloud", name: "Cloud computer", publicKey: fakeHostKey(sandboxId) }]);
    expect(await directory()).toMatchObject([{ addresses: [`wss://${sandboxId}-28655.on.boat.test`] }]);

    // D-05: past its first pairing, an offer goes only to a computer of the
    // account, bound to its directory key; phones and browsers need none.
    const pairPath = `/cloud/${u.orgId}/computers/${created.id}/pair`;
    const refusal = async (body: unknown) => {
      const res = await call("POST", pairPath, userBearer(u), body);
      expect(res.status).toBe(409);
      return ((await res.json()) as { error: string }).error;
    };
    expect(await refusal({ name: "Daniels MacBook" })).toBe("update_required");
    expect(await refusal({ name: "Daniels MacBook", deviceId: "mac-nobody" })).toBe("not_in_directory");
    await publishDevice(u, "phone-pixel", "phone");
    expect(await refusal({ name: "Pixel", deviceId: "phone-pixel" })).toBe("use_account");
    const macKey = await publishDevice(u, "mac-1", "computer");
    const bound = await call("POST", pairPath, userBearer(u), { name: "Daniels MacBook", deviceId: "mac-1" });
    expect(bound.status, await bound.clone().text()).toBe(200);
    const boundRun = (await boatState()).calls.filter((c) => c.sandboxId === sandboxId && c.path.endsWith("/commands")).at(-1);
    expect(boundRun?.body?.command).toContain(`HALTERIO_APPROVE_KEY='${macKey}'`);
    expect(await refusal({ name: "Daniels MacBook", deviceId: "bad id!" }).catch(() => "bad_request")).toBe("bad_request");

    // Later output can't move it: another key or another id is refused, and
    // the pinned entry stays.
    await boatControl("__set", { sandboxId, offerKey: "x".repeat(43) });
    const swapped = await call("POST", `/cloud/${u.orgId}/computers/${created.id}/pair`, userBearer(u), { name: "Daniels MacBook", deviceId: "mac-1" });
    expect(swapped.status).toBe(409);
    expect(((await swapped.json()) as { error: string }).error).toBe("identity_changed");
    await boatControl("__set", { sandboxId, offerKey: fakeHostKey(sandboxId), offerId: "laptop-c" });
    expect((await call("POST", `/cloud/${u.orgId}/computers/${created.id}/pair`, userBearer(u), { name: "Daniels MacBook", deviceId: "mac-1" })).status).toBe(409);
    expect((await list(u)).computers[0]!.deviceId).toBe(`dev-${sandboxId}`);
    expect((await directory()).find((d) => d.kind === "cloud")).toMatchObject({ deviceId: `dev-${sandboxId}`, publicKey: fakeHostKey(sandboxId) });
    await boatControl("__set", { sandboxId, offerId: `dev-${sandboxId}` });
    expect((await call("POST", `/cloud/${u.orgId}/computers/${created.id}/pair`, userBearer(u), { name: "Daniels MacBook", deviceId: "mac-1" })).status).toBe(200);
    const runnerPair = await call("POST", `/cloud/${u.orgId}/computers/${created.id}/pair`, `Bearer runner:${u.userId}@${u.orgId}:cloud-x`, {});
    expect(runnerPair.status).toBe(403);

    // Its screen: a page that plays the desktop or only the browser, for the
    // owner's app, with Boat's own overlay off.
    const screenPath = `/cloud/${u.orgId}/computers/${created.id}/screen`;
    expect((await call("POST", screenPath, userBearer(u), { view: "terminal" })).status).toBe(400);
    expect((await call("POST", screenPath, userBearer(u), { view: "desktop", theme: "pink" })).status).toBe(400);
    const desktop = await call("POST", screenPath, userBearer(u), { view: "desktop", theme: "light" });
    expect(desktop.status, await desktop.clone().text()).toBe(200);
    const shown = (await desktop.json()) as { view: string; url: string; expiresAt: number };
    expect(shown.view).toBe("desktop");
    expect(shown.url).toBe(
      `https://${sandboxId}-desktop.on.boat.dev/stream.html?hostId=1&appId=2&theme=light&width=1920&height=1080&fps=60&overlay=0#token=stream-secret`
    );
    expect(shown.expiresAt).toBeGreaterThan(Date.now());
    const browser = await call("POST", screenPath, userBearer(u), { view: "browser" });
    expect(((await browser.json()) as { url: string }).url).toBe(
      `https://${sandboxId}-8190.on.boat.dev/stream.html?_token=port-secret&hostId=1&appId=2&theme=dark&width=1920&height=1080&fps=60&overlay=0#token=stream-secret`
    );
    // A link for that browser, which takes no paste: told to the machine.
    const openPath = `/cloud/${u.orgId}/computers/${created.id}/open`;
    const opened = await call("POST", openPath, userBearer(u), { url: "http://localhost:5173/" });
    expect(opened.status, await opened.clone().text()).toBe(200);
    expect(await opened.json()).toEqual({ ok: true });
    for (const url of [undefined, "", "localhost:5173", "file:///etc/passwd", "chrome://policy", "javascript:alert(1)", "https://me:secret@example.com/", `https://example.com/${"a".repeat(5000)}`]) {
      expect((await call("POST", openPath, userBearer(u), { url })).status, String(url).slice(0, 40)).toBe(400);
    }
    expect((await call("POST", openPath, `Bearer runner:${u.userId}@${u.orgId}:cloud-x`, { url: "http://localhost:5173/" })).status).toBe(403);
    // A stream Boat is still preparing is asked for again before the app has to.
    await boatControl("__fail", { sandboxId, op: "desktop", status: 503, code: "desktop_not_ready" });
    expect((await call("POST", screenPath, userBearer(u), { view: "desktop" })).status).toBe(200);
    // One Boat isn't done preparing within the request is "pending", not an
    // error: the app asks again. Nothing about it restarts the idle window.
    await boatControl("__fail", { sandboxId, op: "browser", status: 503, code: "browser_not_ready", times: 99 });
    const pending = await call("POST", screenPath, userBearer(u), { view: "browser" });
    expect(pending.status).toBe(200);
    expect(await pending.json()).toEqual({ view: "browser", pending: true });
    await boatControl("__clear", { sandboxId });
    // A Boat key without the `desktop` action says what to fix.
    await boatControl("__fail", { sandboxId, op: "browser", status: 403, code: "api_key_action_forbidden", action: "desktop" });
    const noScope = await call("POST", screenPath, userBearer(u), { view: "browser" });
    expect(noScope.status).toBe(402);
    expect(await noScope.json()).toEqual({
      error: "provider_refused",
      message: "Your cloud provider said no: Halterio may not do this in your Boat account. Connect Boat again and allow “desktop”."
    });
    expect((await call("POST", screenPath, `Bearer runner:${u.userId}@${u.orgId}:cloud-x`, { view: "desktop" })).status).toBe(403);

    // As many as they like.
    for (let n = 2; n <= 5; n++) expect((await add(u, { machine: n === 2 ? "large" : "default" })).status).toBe(200);
  });

  it("stop, start and delete; the ledger keeps what was made and deleted", async () => {
    const u = newUser("cc");
    await connectBoat(u);
    const { id } = (await (await add(u)).json()) as Computer;
    const ready = (await waitFor(u, id, "ready"))!;
    const sandboxId = ready.sandbox!.id;

    const paired = await call("POST", `/cloud/${u.orgId}/computers/${id}/pair`, userBearer(u));
    expect(paired.status).toBe(200);
    expect(ready.stoppedAt).toBeUndefined();
    const beforeStop = Date.now();
    expect((await act(u, id, "stop")).status).toBe(200);
    const stopped = (await waitFor(u, id, "stopped"))!;
    expect(stopped.sandbox?.id).toBe(sandboxId);
    // Since when it's stopped: the apps warn before the provider deletes its disk (HC5).
    expect(stopped.stoppedAt).toBeGreaterThanOrEqual(beforeStop);
    expect(stopped.stoppedAt).toBeLessThanOrEqual(Date.now());
    const asleep = await call("POST", `/cloud/${u.orgId}/computers/${id}/pair`, userBearer(u));
    expect(asleep.status).toBe(409);
    // Looking never starts a machine: a stopped computer has no screen.
    const dark = await call("POST", `/cloud/${u.orgId}/computers/${id}/screen`, userBearer(u), { view: "desktop" });
    expect(dark.status).toBe(409);
    expect((await dark.json()) as { error: string; message: string }).toEqual({ error: "not_ready", message: "Start this Cloud computer first." });
    const link = await call("POST", `/cloud/${u.orgId}/computers/${id}/open`, userBearer(u), { url: "http://localhost:5173/" });
    expect(link.status).toBe(409);
    expect((await act(u, id, "start")).status).toBe(200);
    expect((await waitFor(u, id, "ready"))?.stoppedAt).toBeUndefined();
    const record = await runInDurableObject(account(u), (instance) => (instance as unknown as { computers: Map<string, { stoppedAt?: number }> }).computers.get(id));
    expect(record?.stoppedAt).toBeUndefined();

    expect((await remove(u, id)).status).toBe(200);
    await waitFor(u, id, "gone");
    expect((await boatState()).sandboxes.find((s) => s.id === sandboxId)?.deleted).toBe(true);
    // A deleted computer leaves the account device directory.
    const listed = ((await (await call("GET", "/account/devices", userBearer(u))).json()) as { devices: { deviceId: string; revokedAt?: number }[] }).devices;
    expect(listed.find((d) => d.deviceId === `dev-${sandboxId}`)?.revokedAt).toBeGreaterThan(0);
    const rows = await runInDurableObject(account(u), (_i, state) => {
      ensureLedgerTables(state.storage.sql);
      return listSandboxes(state.storage.sql);
    });
    const row = rows.find((r) => r.sandboxId === sandboxId)!;
    expect(row.chatId).toBe(id);
    expect(row.deletedAt).toBeGreaterThan(0);
    // Room for a new one once it's gone.
    expect((await add(u)).status).toBe(200);
  });

  it("refuse machine callers and unknown sizes or providers", async () => {
    const u = newUser("cc");
    await connectBoat(u);
    const runner = await call("POST", `/cloud/${u.orgId}/computers`, `Bearer runner:${u.userId}@${u.orgId}:cloud-x`, {});
    expect(runner.status).toBe(403);
    expect((await add(u, { machine: "huge" })).status).toBe(400);
    const elsewhere = await add(u, { provider: "sprites" });
    expect(elsewhere.status).toBe(402);
    expect(((await elsewhere.json()) as { error: string }).error).toBe("provider_not_connected");
  });

  it("stop after the idle window; a busy engine declines; an old one isn't stopped at once", async () => {
    const u = newUser("cc");
    await connectBoat(u);
    const { id } = (await (await add(u)).json()) as Computer;
    const sandboxId = (await waitFor(u, id, "ready"))!.sandbox!.id;
    type Account = { computers: Map<string, { idleCheckAt?: number; lastActiveAt?: number; state: string }>; alarm(): Promise<void> };
    // As if it became ready (or was last paired) long ago, and the check is due.
    const checkNow = () =>
      runInDurableObject(account(u), async (instance) => {
        const self = instance as unknown as Account;
        self.computers.get(id)!.idleCheckAt = 0;
        self.computers.get(id)!.lastActiveAt = 0;
        await self.alarm();
        return self.computers.get(id)!.idleCheckAt;
      });
    const set = (body: Record<string, unknown>) => boatControl("__set", { sandboxId, ...body });

    // An engine without `halterio idle`: left running, for a few windows.
    expect(await checkNow()).toBeGreaterThan(Date.now() + 25 * 60_000);
    expect((await list(u)).computers[0]!.state).toBe("ready");

    // Busy: checked again soon.
    await set({ idle: { busy: true } });
    const busyNext = await checkNow();
    expect(busyNext).toBeLessThan(Date.now() + 6 * 60_000);
    expect((await list(u)).computers[0]!.state).toBe("ready");

    // Idle for a short while: checked when the window would end.
    const since = Date.now() - 10 * 60_000;
    await set({ idle: { busy: false, idleSinceMs: since } });
    const shortNext = await checkNow();
    expect(shortNext).toBeGreaterThanOrEqual(since + 30 * 60_000 - 1000);

    // Idle long enough, but a turn starts as it stops: declined, still up.
    await set({ idle: { busy: false, idleSinceMs: Date.now() - 2 * 3_600_000 }, quiesceExit: 75 });
    await checkNow();
    await expect.poll(async () => (await boatState()).calls.some((c) => c.sandboxId === sandboxId && c.body?.command === "halterio quiesce")).toBe(true);
    await waitFor(u, id, "ready");
    expect((await boatState()).sandboxes.find((s) => s.id === sandboxId)!.state).not.toBe("archived");

    // Idle and willing: stopped.
    await set({ quiesceExit: 0 });
    await checkNow();
    await waitFor(u, id, "stopped");
  });

  it("an automation keeps a computer up for a close run, and wakes it for a later one", async () => {
    const u = newUser("cc");
    await connectBoat(u);
    const { id } = (await (await add(u)).json()) as Computer;
    const sandboxId = (await waitFor(u, id, "ready"))!.sandbox!.id;
    type Rec = { idleCheckAt?: number; lastActiveAt?: number; wakeAt?: number; state: string };
    type Account = { computers: Map<string, Rec>; alarm(): Promise<void> };
    const checkNow = () =>
      runInDurableObject(account(u), async (instance) => {
        const self = instance as unknown as Account;
        self.computers.get(id)!.idleCheckAt = 0;
        self.computers.get(id)!.lastActiveAt = 0;
        await self.alarm();
        return { ...self.computers.get(id)! };
      });
    const set = (body: Record<string, unknown>) => boatControl("__set", { sandboxId, ...body });
    const longIdle = Date.now() - 2 * 3_600_000;

    // A run in 10 minutes: stays up, checked again after it.
    const soon = Date.now() + 10 * 60_000;
    await set({ idle: { busy: false, idleSinceMs: longIdle, nextRunMs: soon }, quiesceExit: 0 });
    const kept = await checkNow();
    expect(kept.state).toBe("ready");
    expect(kept.idleCheckAt).toBe(soon + 5 * 60_000);

    // A run in 3 hours: stopped, to start 5 minutes ahead of it.
    const later = Date.now() + 3 * 3_600_000;
    await set({ idle: { busy: false, idleSinceMs: longIdle, nextRunMs: later } });
    expect((await checkNow()).wakeAt).toBe(later - 5 * 60_000);
    await waitFor(u, id, "stopped");

    // The wake is due: started like Settings → Cloud's Start.
    await runInDurableObject(account(u), async (instance) => {
      const self = instance as unknown as Account;
      expect(self.computers.get(id)!.wakeAt).toBe(later - 5 * 60_000);
      self.computers.get(id)!.wakeAt = Date.now() - 1;
      await self.alarm();
      expect(self.computers.get(id)!.wakeAt).toBeUndefined();
    });
    await waitFor(u, id, "ready");
  });

  it("a computer the person stopped isn't woken for an automation", async () => {
    const u = newUser("cc");
    await connectBoat(u);
    const { id } = (await (await add(u)).json()) as Computer;
    await waitFor(u, id, "ready");
    type Account = { computers: Map<string, { wakeAt?: number; state: string }>; alarm(): Promise<void> };
    await runInDurableObject(account(u), async (instance) => {
      (instance as unknown as Account).computers.get(id)!.wakeAt = Date.now() + 3_600_000;
    });
    await act(u, id, "stop");
    await waitFor(u, id, "stopped");
    await runInDurableObject(account(u), async (instance) => {
      expect((instance as unknown as Account).computers.get(id)!.wakeAt).toBeUndefined();
    });
  });

  describe("updates (HC13)", () => {
    /** A running computer, with the release it installed at create. */
    const running = async () => {
      const u = newUser("cc");
      await connectBoat(u);
      await env.RELEASES.put("latest.txt", "0.5.0\n");
      const { id } = (await (await add(u)).json()) as Computer;
      const ready = (await waitFor(u, id, "ready"))!;
      const sandboxId = ready.sandbox!.id;
      const set = (body: Record<string, unknown>) => boatControl("__set", { sandboxId, ...body });
      const commands = async () =>
        (await boatState()).calls
          .filter((c) => c.sandboxId === sandboxId && c.path.endsWith("/commands"))
          .map((c) => String((c.body as { command?: unknown } | undefined)?.command ?? ""));
      const installs = async () => (await commands()).filter((c) => c.includes("HALTERIO_RELEASES_URL=")).length;
      const ledger = () =>
        runInDurableObject(account(u), (_i, state) =>
          [...state.storage.sql.exec("SELECT event, detail FROM ledger WHERE chat_id = ? ORDER BY seq", id)].map(
            (r) => `${r.event}: ${r.detail ?? ""}`
          )
        );
      return { u, id, ready, sandboxId, set, commands, installs, ledger };
    };

    it("record the version; update and start install the latest release", async () => {
      const { u, id, ready, set, installs, ledger } = await running();
      expect(ready.version).toBe("0.5.0");
      expect((await list(u)).latestVersion).toBe("0.5.0");
      expect(await installs()).toBe(1);

      // A new release: the running machine updates to it.
      await env.RELEASES.put("latest.txt", "0.5.1");
      await set({ halterio: "0.5.1" });
      expect((await list(u)).latestVersion).toBe("0.5.1");
      const updating = await act(u, id, "update");
      expect(updating.status, await updating.clone().text()).toBe(200);
      expect(await updating.json()).toMatchObject({ state: "updating", version: "0.5.0" });
      expect((await waitFor(u, id, "ready"))!.version).toBe("0.5.1");
      expect(await installs()).toBe(2);
      expect(await ledger()).toContain("update: 0.5.0 -> 0.5.1");

      // Stopped, it updates as it starts instead.
      expect((await act(u, id, "stop")).status).toBe(200);
      await waitFor(u, id, "stopped");
      const refused = await act(u, id, "update");
      expect(refused.status).toBe(409);
      expect(((await refused.json()) as { message: string }).message).toMatch(/updates as it starts/);
      await set({ halterio: "0.5.2" });
      expect((await act(u, id, "start")).status).toBe(200);
      expect((await waitFor(u, id, "ready"))!.version).toBe("0.5.2");
      expect(await installs()).toBe(3);
    });

    it("a start whose install fails still starts the installed engine", async () => {
      const { u, id, set, commands } = await running();
      expect((await act(u, id, "stop")).status).toBe(200);
      await waitFor(u, id, "stopped");
      await set({ installExit: 1, halterio: "0.6.0" });
      expect((await act(u, id, "start")).status).toBe(200);
      const ready = (await waitFor(u, id, "ready"))!;
      expect(ready.version).toBe("0.5.0");
      // The last thing before its vault identity, which needs the engine up.
      const ran = (await commands()).filter((command) => !command.includes("halterio vault-enroll"));
      expect(ran.at(-1)).toContain("systemctl start halterio.service");
    });

    it("a busy engine: refused up front, or deferred by the installer", async () => {
      const { u, id, set, ledger } = await running();
      await set({ idle: { busy: true }, halterio: "0.5.0" });
      const busy = await act(u, id, "update");
      expect(busy.status).toBe(409);
      expect(((await busy.json()) as { error: string }).error).toBe("engine_busy");
      expect((await list(u)).computers[0]!.state).toBe("ready");

      // Idle when asked, busy by the time the installer runs: it keeps the
      // release it has and the computer reads ready on it.
      await set({ idle: { busy: false, idleSinceMs: Date.now() }, installDeferred: "busy: a turn is running" });
      expect((await act(u, id, "update")).status).toBe(200);
      expect((await waitFor(u, id, "ready"))!.version).toBe("0.5.0");
      expect(await ledger()).toContain("update: deferred: busy: a turn is running");
    });

    it("a failed update reads as an error that Start recovers from", async () => {
      const { u, id, set } = await running();
      await set({ installExit: 1 });
      expect((await act(u, id, "update")).status).toBe(200);
      const failed = (await waitFor(u, id, "error", 25_000))!;
      expect(failed.failedAction).toBe("update");
      expect(failed.error).toMatch(/Installing Halterio failed/);
      await set({ installExit: 0, halterio: "0.5.1" });
      expect((await act(u, id, "start")).status).toBe(200);
      expect((await waitFor(u, id, "ready"))!.version).toBe("0.5.1");
    });
  });

  it("another user can't touch them", async () => {
    const u = newUser("cc");
    const other = newUser("cc");
    await connectBoat(u);
    const { id } = (await (await add(u)).json()) as Computer;
    expect((await call("DELETE", `/cloud/${other.orgId}/computers/${id}`, userBearer(other))).status).toBe(404);
    await connectBoat(other);
    expect((await list(other)).computers).toEqual([]);
    await waitFor(u, id, "ready");
  });
});

describe("Cloud computer API keys", () => {
  const vaultCalls = async (method: string) => (await env.VAULT.calls()).filter((c) => c.method === method);
  /** The vault enrollment the edge ran on the machine: `{org}.{user}.{device}.{code}` and its edge. */
  const enrollments = async (sandboxId: string) =>
    (await boatState()).calls
      .filter((c) => c.sandboxId === sandboxId && c.path.endsWith("/commands"))
      .map((c) => /HALTERIO_VAULT_ENROLL='([^']+)' HALTERIO_VAULT_EDGE='([^']+)' halterio vault-enroll/.exec(String(c.body?.command)))
      .filter((m) => m !== null)
      .map((m) => {
        const [orgId, userId, deviceId, code] = m![1]!.split(".");
        return { orgId, userId, deviceId: deviceId!, code: code!, edge: m![2] };
      });

  it("enroll the computer under Cloud for grants only, and revoke it on delete", async () => {
    const u = newUser("cck");
    const { accountDeviceId } = await enableCloud(u);
    const { id } = (await (await add(u)).json()) as Computer;
    const ready = (await waitFor(u, id, "ready"))!;
    const sandboxId = ready.sandbox!.id;
    const [vault] = await enrollments(sandboxId);
    expect(vault).toMatchObject({ orgId: u.orgId, userId: u.userId, edge: "https://edge.test" });
    expect(vault!.deviceId).toMatch(/^cloud-/);
    // Not the machine's engine device: pairing and Direct Link are untouched.
    expect(vault!.deviceId).not.toBe(ready.deviceId);

    const key = await runnerKey();
    const enrolled = await enroll(u, vault!.deviceId, vault!.code, key.publicKey);
    expect(enrolled.status, await enrolled.clone().text()).toBe(200);
    expect((await vaultCalls("enrollDevice")).find((c) => (c.args[1] as { deviceId: string }).deviceId === vault!.deviceId)?.args).toEqual([
      { userId: u.userId, orgId: "org1", kind: "user" },
      { deviceId: vault!.deviceId, kind: "cloud", publicKey: key.publicKey, parentId: accountDeviceId }
    ]);
    // A retry with the same key is fine; the code is spent for any other.
    expect((await enroll(u, vault!.deviceId, vault!.code, key.publicKey)).status).toBe(200);
    expect((await enroll(u, vault!.deviceId, vault!.code, (await runnerKey()).publicKey)).status).toBe(409);

    // Its token: its own grants, nothing a session machine may do.
    const bearer = `Bearer ${await runnerToken(u, vault!.deviceId, key)}`;
    const grant = { provider: "anthropic-key", deviceId: vault!.deviceId, ts: Date.now(), sig: "c2ln" };
    expect((await call("POST", "/vault/org1/grant", bearer, grant)).status).toBe(200);
    expect((await vaultCalls("grant")).at(-1)!.args[0]).toEqual({ userId: u.userId, orgId: "org1", kind: "runner", deviceId: vault!.deviceId });
    expect((await call("POST", "/vault/org1/grant", bearer, { ...grant, deviceId: "laptop-1" })).status).toBe(403);
    // GitHub, one repository at a time (HC11): the vault mints the token for
    // that repository, once the person's app allowed it; no repository named
    // is refused here.
    expect((await call("POST", "/vault/org1/grant", bearer, { ...grant, provider: "github", repo: "acme/app" })).status).toBe(403);
    expect((await call("POST", `/cloud/org1/computers/${id}/repos`, userBearer(u), { repo: "Acme/App" })).status).toBe(200);
    expect((await call("POST", "/vault/org1/grant", bearer, { ...grant, provider: "github", repo: "acme/app" })).status).toBe(200);
    expect((await vaultCalls("grant")).at(-1)!.args[1]).toMatchObject({ provider: "github", repo: "acme/app" });
    expect((await call("POST", "/vault/org1/grant", bearer, { ...grant, provider: "github" })).status).toBe(403);
    // The device's word on the repository goes to the vault as it came (C-08).
    expect((await call("POST", "/vault/org1/grant", bearer, { ...grant, provider: "github", repo: "acme/app", repoSig: "c2ln" })).status).toBe(200);
    expect((await vaultCalls("grant")).at(-1)!.args[1]).toMatchObject({ repo: "acme/app", repoSig: "c2ln" });
    expect((await call("GET", "/registry/org1/rows", bearer)).status).toBe(403);
    expect((await call("POST", "/runner/heartbeat", bearer, { activeRuns: 0, clients: 0 })).status).toBe(403);
    expect((await call("GET", `/device/${vault!.deviceId}/ws?role=host`, bearer)).status).toBe(403);
    expect((await call("POST", "/cloud/org1/sessions", bearer, { chatId: "x", spaceId: "y" })).status).toBe(403);
    const replay = await requestToken(u, vault!.deviceId, key, 1);
    expect(replay.status).toBe(401);

    // An update doesn't re-enroll an enrolled computer.
    expect((await act(u, id, "update")).status).toBe(200);
    await waitFor(u, id, "ready");
    expect(await enrollments(sandboxId)).toHaveLength(1);

    // Deleting it ends its key access before the machine goes.
    expect((await remove(u, id)).status).toBe(200);
    await expect.poll(async () => (await vaultCalls("revokeDevice")).some((c) => c.args[1] === vault!.deviceId)).toBe(true);
    await waitFor(u, id, "gone");
    expect((await requestToken(u, vault!.deviceId, key, Date.now() + 5)).status).toBe(403);
  });

  it("gives a computer only the GitHub repositories the person's app allowed (C-02)", async () => {
    const u = newUser("cca");
    await connectBoat(u);
    const { id } = (await (await add(u)).json()) as Computer;
    const sandboxId = (await waitFor(u, id, "ready"))!.sandbox!.id;
    const [vault] = await enrollments(sandboxId);
    const key = await runnerKey();
    expect((await enroll(u, vault!.deviceId, vault!.code, key.publicKey)).status).toBe(200);
    const bearer = `Bearer ${await runnerToken(u, vault!.deviceId, key)}`;
    const ask = (repo: string) => call("POST", "/vault/org1/grant", bearer, { provider: "github", deviceId: vault!.deviceId, ts: Date.now(), sig: "c2ln", repo });
    const allow = (who: string, computer: string, repo: unknown) => call("POST", `/cloud/${u.orgId}/computers/${computer}/repos`, who, { repo });

    const refused = await ask("acme/app");
    expect(refused.status).toBe(403);
    const reason = (await refused.json()) as { error: string; message: string };
    expect(reason.error).toBe("repository_not_allowed");
    expect(reason.message).toContain("acme/app");
    // The computer can't allow itself, and nobody else's app can either.
    expect((await allow(bearer, id, "acme/app")).status).toBe(403);
    expect((await allow(userBearer(newUser("cca2")), id, "acme/app")).status).not.toBe(200);
    for (const bad of ["acme", "acme/app/more", "", 3, undefined]) expect((await allow(userBearer(u), id, bad)).status).toBe(400);
    expect((await allow(userBearer(u), "cc-nobody", "acme/app")).status).toBe(404);
    expect((await ask("acme/app")).status).toBe(403);

    expect((await allow(userBearer(u), id, "Acme/App")).status).toBe(200);
    expect((await ask("acme/app")).status).toBe(200);
    expect((await ask("acme/other")).status).toBe(403);
    // By the device id its engine paired with, as the phones know it.
    expect((await call("POST", `/cloud/${u.orgId}/computers/${id}/pair`, userBearer(u), { name: "Phone" })).status).toBe(200);
    expect((await allow(userBearer(u), `dev-${sandboxId}`, "acme/other")).status).toBe(200);
    expect((await ask("acme/other")).status).toBe(200);
  });

  it("lets a computer name its own repositories until the day that ends, so many a day (C-02)", async () => {
    const u = newUser("ccr");
    await enableCloud(u);
    const { id } = (await (await add(u)).json()) as Computer;
    const until = (day: string) =>
      runInDurableObject(account(u), (instance) => {
        const c = instance as unknown as { env: Env };
        c.env = { ...c.env, OPEN_COMPUTER_REPOS_UNTIL: day };
      });
    await until(new Date(Date.now() + 3600_000).toISOString());
    const [vault] = await enrollments((await waitFor(u, id, "ready"))!.sandbox!.id);
    const key = await runnerKey();
    expect((await enroll(u, vault!.deviceId, vault!.code, key.publicKey)).status).toBe(200);
    const bearer = `Bearer ${await runnerToken(u, vault!.deviceId, key)}`;
    const ask = (repo: string) => call("POST", "/vault/org1/grant", bearer, { provider: "github", deviceId: vault!.deviceId, ts: Date.now(), sig: "c2ln", repo });
    for (let i = 0; i < MAX_NEW_REPOS_PER_DAY; i++) expect((await ask(`acme/app-${i}`)).status).toBe(200);
    const over = await ask("acme/one-more");
    expect(over.status).toBe(429);
    expect(await over.json()).toMatchObject({ error: "too_many_repositories" });
    // What it already works on goes on, whatever the spelling.
    expect((await ask("Acme/App-3")).status).toBe(200);
    // A day later there is room again.
    await runInDurableObject(account(u), (instance) => {
      const c = (instance as unknown as { computers: Map<string, { githubRepos?: Record<string, number> }> }).computers.get(id)!;
      c.githubRepos = Object.fromEntries(Object.entries(c.githubRepos!).map(([repo, at]) => [repo, at - 25 * 3600_000]));
    });
    expect((await ask("acme/one-more")).status).toBe(200);
    // Once the day has come it keeps what it had, and gets nothing new.
    await until(new Date(Date.now() - 1000).toISOString());
    expect((await ask("acme/app-3")).status).toBe(200);
    expect((await ask("acme/app-new")).status).toBe(403);
  });

  it("an enrollment code nobody used in time is worth nothing (C-07)", async () => {
    const u = newUser("cce");
    await enableCloud(u);
    const { id } = (await (await add(u)).json()) as Computer;
    const [vault] = await enrollments((await waitFor(u, id, "ready"))!.sandbox!.id);
    await runInDurableObject(account(u), (instance) => {
      const c = (instance as unknown as { computers: Map<string, { vault?: { enrollUntil?: number } }> }).computers.get(id)!;
      expect(c.vault!.enrollUntil).toBeGreaterThan(Date.now() + 50 * 60_000);
      c.vault!.enrollUntil = Date.now() - 1;
    });
    const late = await enroll(u, vault!.deviceId, vault!.code, (await runnerKey()).publicKey);
    expect(late.status).toBe(403);
    expect(await late.json()).toMatchObject({ error: "code_expired" });
  });

  it("pair only what the account lock approves, and never under another device's identity (EC-1, EC-4)", async () => {
    const u = newUser("cclk");
    await connectBoat(u);
    const { id } = (await (await add(u)).json()) as Computer;
    const sandboxId = (await waitFor(u, id, "ready"))!.sandbox!.id;
    const pairPath = `/cloud/${u.orgId}/computers/${id}/pair`;

    // EC-4: a machine that names the person's laptop (its id, or its key)
    // at its first pairing gets nothing, and nothing is pinned.
    const mac = await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]) as CryptoKeyPair;
    const macSigning = b64url((await crypto.subtle.exportKey("raw", mac.publicKey)) as ArrayBuffer);
    const sign = async (message: string) => b64url(await crypto.subtle.sign({ name: "Ed25519" }, mac.privateKey, new TextEncoder().encode(message)));
    const macKey = b64url(crypto.getRandomValues(new Uint8Array(32)));
    const published = await call("POST", "/account/devices", userBearer(u), {
      deviceId: "mac-1",
      kind: "computer",
      name: "Studio",
      platform: "macos",
      publicKey: macKey,
      signingKey: macSigning,
      proof: await sign(proofMessage(u.userId, { deviceId: "mac-1", kind: "computer", publicKey: macKey, signingKey: macSigning }))
    });
    expect(published.status).toBe(200);
    await boatControl("__set", { sandboxId, offerId: "mac-1" });
    const taken = await call("POST", pairPath, userBearer(u), { name: "Studio" });
    expect(taken.status).toBe(409);
    expect(((await taken.json()) as { error: string }).error).toBe("identity_taken");
    await boatControl("__set", { sandboxId, offerId: `dev-${sandboxId}`, offerKey: macKey });
    expect((await call("POST", pairPath, userBearer(u), { name: "Studio" })).status).toBe(409);
    expect((await list(u)).computers[0]!.deviceId).toBeUndefined();
    await boatControl("__set", { sandboxId, offerKey: fakeHostKey(sandboxId) });
    expect((await call("POST", pairPath, userBearer(u), { name: "Studio", deviceId: "mac-1" })).status).toBe(200);

    // EC-1: the lock comes on with the mac as its root. A computer a token
    // holder publishes afterwards gets no offer; the mac still does.
    type Entry = { deviceId: string; kind: string; publicKey: string; signingKey?: string; admission?: number };
    const entries = (await (await call("GET", "/account/devices", userBearer(u))).json()) as { devices: Entry[] };
    const own = entries.devices.find((d) => d.deviceId === "mac-1")!;
    const lock = { enabled: true, generation: 1, seq: 1, rootDeviceId: "mac-1", by: "mac-1" };
    const on = await call("POST", "/account/lock", userBearer(u), {
      lock: { ...lock, sig: await sign(lockMessage(u.userId, lock)) },
      approvals: [{ deviceId: "mac-1", approval: { deviceId: "mac-1", generation: 1, sig: await sign(approvalMessage(u.userId, 1, "mac-1", own)) } }]
    });
    expect(on.status, await on.clone().text()).toBe(200);
    await publishDevice(u, "intruder", "computer");
    const refused = await call("POST", pairPath, userBearer(u), { name: "Intruder", deviceId: "intruder" });
    expect(refused.status).toBe(403);
    expect(((await refused.json()) as { error: string }).error).toBe("not_approved");
    expect((await call("POST", pairPath, userBearer(u), { name: "Studio", deviceId: "mac-1" })).status).toBe(200);
  });

  // F3-2: a Cloud computer that was never paired is no way around the lock:
  // an app that names no device gets no offer while the lock is on.
  it("refuse a first pairing that names no device while the account lock is on", async () => {
    const u = newUser("cclf");
    await connectBoat(u);
    const { id } = (await (await add(u)).json()) as Computer;
    await waitFor(u, id, "ready");
    const pairPath = `/cloud/${u.orgId}/computers/${id}/pair`;
    const mac = await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]) as CryptoKeyPair;
    const macSigning = b64url((await crypto.subtle.exportKey("raw", mac.publicKey)) as ArrayBuffer);
    const sign = async (message: string) => b64url(await crypto.subtle.sign({ name: "Ed25519" }, mac.privateKey, new TextEncoder().encode(message)));
    const macKey = b64url(crypto.getRandomValues(new Uint8Array(32)));
    expect(
      (
        await call("POST", "/account/devices", userBearer(u), {
          deviceId: "mac-1",
          kind: "computer",
          name: "Studio",
          platform: "macos",
          publicKey: macKey,
          signingKey: macSigning,
          proof: await sign(proofMessage(u.userId, { deviceId: "mac-1", kind: "computer", publicKey: macKey, signingKey: macSigning }))
        })
      ).status
    ).toBe(200);
    type Entry = { deviceId: string; kind: string; publicKey: string; signingKey?: string; admission?: number };
    const entries = (await (await call("GET", "/account/devices", userBearer(u))).json()) as { devices: Entry[] };
    const own = entries.devices.find((d) => d.deviceId === "mac-1")!;
    const lock = { enabled: true, generation: 1, seq: 1, rootDeviceId: "mac-1", by: "mac-1" };
    const on = await call("POST", "/account/lock", userBearer(u), {
      lock: { ...lock, sig: await sign(lockMessage(u.userId, lock)) },
      approvals: [{ deviceId: "mac-1", approval: { deviceId: "mac-1", generation: 1, sig: await sign(approvalMessage(u.userId, 1, "mac-1", own)) } }]
    });
    expect(on.status, await on.clone().text()).toBe(200);
    const bare = await call("POST", pairPath, userBearer(u), { name: "Intruder" });
    expect(bare.status).toBe(409);
    expect(((await bare.json()) as { error: string }).error).toBe("update_required");
    expect((await list(u)).computers[0]!.deviceId).toBeUndefined();
    expect((await call("POST", pairPath, userBearer(u), { name: "Studio", deviceId: "mac-1" })).status).toBe(200);
  });

  it("give the computer a link token: the directory, read only, and its own device room", async () => {
    const u = newUser("ccl");
    await enableCloud(u);
    const { id } = (await (await add(u)).json()) as Computer;
    const ready = (await waitFor(u, id, "ready"))!;
    const sandboxId = ready.sandbox!.id;
    const [vault] = await enrollments(sandboxId);
    const key = await runnerKey();
    expect((await enroll(u, vault!.deviceId, vault!.code, key.publicKey)).status).toBe(200);
    const linkToken = async (ts = Date.now()) =>
      call("POST", "/runner/token", undefined, {
        ...u,
        deviceId: vault!.deviceId,
        ts,
        scope: "link",
        sig: await key.sign(runnerTokenMessage(u.orgId, u.userId, vault!.deviceId, ts))
      });
    // Not before its engine reported its Direct Link id (its first pairing).
    expect((await linkToken()).status).toBe(409);
    expect((await call("POST", `/cloud/${u.orgId}/computers/${id}/pair`, userBearer(u), { name: "Mac" })).status).toBe(200);
    const engineId = `dev-${sandboxId}`;
    const minted = await linkToken(Date.now() + 1);
    expect(minted.status, await minted.clone().text()).toBe(200);
    const bearer = `Bearer ${((await minted.json()) as { accessToken: string }).accessToken}`;
    const claims = JSON.parse(atob(bearer.split(".")[1]!.replace(/-/g, "+").replace(/_/g, "/"))) as { dev: string; scp: string };
    expect(claims).toMatchObject({ dev: engineId, scp: "link" });
    // Another scope is refused outright.
    const odd = await call("POST", "/runner/token", undefined, { ...u, deviceId: vault!.deviceId, ts: Date.now() + 2, scope: "admin", sig: "c2ln" });
    expect(odd.status).toBe(400);

    // The directory, read only: its own entry carries its public URL.
    const listed = await call("GET", "/account/devices", bearer);
    expect(listed.status, await listed.clone().text()).toBe(200);
    expect(((await listed.json()) as { devices: unknown[] }).devices).toMatchObject([
      { deviceId: engineId, kind: "cloud", addresses: [`wss://${sandboxId}-28655.on.boat.test`] }
    ]);
    expect((await call("POST", "/account/devices", bearer, { deviceId: engineId, kind: "cloud" })).status).toBe(403);
    expect((await call("POST", `/account/devices/${engineId}/revoke`, bearer, {})).status).toBe(403);
    // Its own device room as its host, nothing else.
    expect((await call("GET", `/device/${engineId}/ws?role=client`, bearer)).status).toBe(403);
    expect((await call("GET", `/device/laptop-1/ws?role=host`, bearer)).status).toBe(403);
    expect((await call("POST", "/vault/org1/grant", bearer, { provider: "anthropic-key", deviceId: vault!.deviceId, ts: 1, sig: "c2ln" })).status).toBe(403);
    expect((await call("GET", "/registry/org1/rows", bearer)).status).toBe(403);
    const host = await call("GET", `/device/${engineId}/ws?role=host`, bearer, undefined, { upgrade: "websocket" });
    expect(host.status).toBe(101);
    const frames: string[] = [];
    host.webSocket!.accept();
    host.webSocket!.binaryType = "arraybuffer";
    host.webSocket!.addEventListener("message", (event) => {
      const data = event.data;
      frames.push(typeof data === "string" ? data : new TextDecoder().decode(data as ArrayBuffer));
    });

    // A directory change nudges its device room, which passes it on.
    await publishDevice(u, "phone-pixel", "phone");
    await expect.poll(() => frames.some((f) => f.includes('"chatId":"account-devices"'))).toBe(true);
    host.webSocket?.close();
  });

  it("adding a computer turns Cloud on for them; one from an earlier Cloud gets another at its next start", async () => {
    // A browser that adds one: no desktop app has turned Cloud on yet.
    const u = newUser("cck");
    await connectBoat(u);
    const state = async () => ((await (await call("GET", "/cloud/org1", userBearer(u))).json()) as { state: string }).state;
    expect(await state()).toBe("off");
    const { id } = (await (await add(u)).json()) as Computer;
    expect(await state()).toBe("ready");
    const sandboxId = (await waitFor(u, id, "ready"))!.sandbox!.id;
    const [first] = await enrollments(sandboxId);
    expect(first?.deviceId).toMatch(/^cloud-/);

    // Turned off, there is nothing to enroll under; the computer stays.
    expect((await call("DELETE", "/cloud/org1", userBearer(u))).status).toBe(200);
    await expect.poll(state).toBe("off");
    expect((await act(u, id, "stop")).status).toBe(200);
    await waitFor(u, id, "stopped");
    expect((await act(u, id, "start")).status).toBe(200);
    await waitFor(u, id, "ready");
    expect(await enrollments(sandboxId)).toHaveLength(1);

    await enableCloud(u);
    expect((await act(u, id, "stop")).status).toBe(200);
    await waitFor(u, id, "stopped");
    expect((await act(u, id, "start")).status).toBe(200);
    await waitFor(u, id, "ready");
    const [, vault] = await enrollments(sandboxId);
    expect(vault?.deviceId).toMatch(/^cloud-/);
    expect(vault!.deviceId).not.toBe(first!.deviceId);
    // Not enrolled yet (the engine never answered): the next update brings a
    // new code for the same vault device.
    expect((await act(u, id, "update")).status).toBe(200);
    await waitFor(u, id, "ready");
    const again = await enrollments(sandboxId);
    expect(again).toHaveLength(3);
    expect(again[2]!.deviceId).toBe(vault!.deviceId);
    expect(again[2]!.code).not.toBe(vault!.code);
    expect((await enroll(u, vault!.deviceId, vault!.code, (await runnerKey()).publicKey)).status).toBe(403);
    expect((await enroll(u, vault!.deviceId, again[2]!.code, (await runnerKey()).publicKey)).status).toBe(200);
  });
});
