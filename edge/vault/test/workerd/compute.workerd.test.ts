/**
 * The compute class (docs/design/cloud-providers.md §3): who may lease a
 * person's Cloud provider credential, the browser sign-in, and the refresh
 * tokens that must never be used twice.
 */
import { env, runInDurableObject } from "cloudflare:test";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ComputeVault } from "../../src/compute-vault";
import { FLOW_TTL_MS } from "../../src/compute-flow";
import { CANDIDATE_TTL_MS } from "../../src/compute";
import type { Env } from "../../src/env";
import { computeStub, devicesStub } from "../../src/names";
import { COMPUTE_OAUTH } from "../../src/providers/compute-oauth";
import { json, mockUpstream, runnerCaller, signedGrant, setup, userCaller, value, vault, type UpstreamCall } from "./helpers";

const BOAT = COMPUTE_OAUTH.boat!;
const REDIRECT = "https://api.halterio.com/cloud/oauth/boat/callback";

const compute = (overrides: Partial<Env> = {}) =>
  new ComputeVault({ ...env, BOAT_OAUTH_CLIENT_ID: "boatapp_test", BOAT_OAUTH_CLIENT_SECRET: "app-secret", ...overrides });
const person = () => userCaller(`user_${crypto.randomUUID()}`);

/** The DOs read the OAuth client from their own env, not the test's. */
beforeEach(() => {
  vi.spyOn(BOAT, "client").mockReturnValue({ id: "boatapp_test", secret: "app-secret" });
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const fields = (call: UpstreamCall) => Object.fromEntries(new URLSearchParams(call.body));

/** Boat's token endpoint: every exchange starts a chain, every refresh moves
 * it on, and an old refresh token ends it. */
const boatOauth = (...lifetimes: number[]) => {
  let n = 0;
  let current = "";
  let ended = false;
  const answer = () => {
    n++;
    current = `boatrt_SECRET_${n}`;
    return json({ access_token: `boat_SECRET_${n}`, expires_in: lifetimes[n - 1] ?? 3600, refresh_token: current, scope: BOAT.scopes.join(" ") });
  };
  const upstream = mockUpstream({
    [BOAT.tokenUrl]: (call) => {
      const form = fields(call);
      if (form.grant_type === "authorization_code") return answer();
      if (ended || form.refresh_token !== current) {
        ended = true;
        return json({ error: "invalid_grant" }, 400);
      }
      return answer();
    },
    [BOAT.revokeUrl!]: () => json({})
  });
  return { ...upstream, end: () => (ended = true) };
};

const signIn = async (caller = person(), code = "code-1") => {
  const start = value(
    await compute().startComputeFlow(caller, "boat", { redirectUri: REDIRECT, who: "ada@example.com", returnTo: "https://app.test/x" })
  );
  const url = new URL(start.url);
  const state = url.searchParams.get("state")!;
  const consent = value(await compute().describeComputeFlow({ provider: "boat", state, code }));
  return { caller, start, url, state, consent, code };
};

const connected = async (caller = person(), connectionId = "cx-1", signedInAs = "ada", code = "code-1") => {
  const flow = await signIn(caller, code);
  const done = value(
    await compute().finishComputeFlow({ provider: "boat", state: flow.state, code: flow.code, confirm: flow.consent.confirm })
  );
  value(await compute().commitCompute(caller, "boat", { credentialId: done.credentialId, connectionId, signIn: signedInAs }));
  return { ...flow, done, connectionId };
};

const use = (connectionId: string, more: object = {}) => ({ connectionId, purpose: "use" as const, ...more });
const cleanup = (connectionId: string) => ({ connectionId, purpose: "cleanup" as const });

describe("a pasted key", () => {
  it("is a candidate until it is committed, and is leased under its connection only", async () => {
    const caller = person();
    const { credentialId } = value(await compute().putComputeKey(caller, "sprites", "org/key-SECRET"));
    expect(value(await compute().leaseCompute(caller, "sprites", use(credentialId))).token).toBe("org/key-SECRET");
    value(await compute().commitCompute(caller, "sprites", { credentialId, connectionId: "cx-a" }));
    expect(value(await compute().leaseCompute(caller, "sprites", use("cx-a")))).toMatchObject({ kind: "key", token: "org/key-SECRET" });

    // Another account under a new id: the old id is never served its key.
    const second = value(await compute().putComputeKey(caller, "sprites", "other-SECRET"));
    value(await compute().commitCompute(caller, "sprites", { credentialId: second.credentialId, connectionId: "cx-b" }));
    expect(await compute().leaseCompute(caller, "sprites", use("cx-a"))).toMatchObject({ ok: false, error: "not_found" });
    expect(value(await compute().leaseCompute(caller, "sprites", use("cx-b"))).token).toBe("other-SECRET");
  });

  it("is kept apart per person, provider and organization", async () => {
    const caller = person();
    const other = { ...caller, orgId: "org_other" };
    const mine = value(await compute().putComputeKey(caller, "sprites", "one-SECRET"));
    value(await compute().commitCompute(caller, "sprites", { credentialId: mine.credentialId, connectionId: "cx-a" }));
    const theirs = value(await compute().putComputeKey(other, "sprites", "two-SECRET"));
    value(await compute().commitCompute(other, "sprites", { credentialId: theirs.credentialId, connectionId: "cx-b" }));

    // Connecting in one organization leaves the other's alone.
    expect(value(await compute().leaseCompute(caller, "sprites", use("cx-a"))).token).toBe("one-SECRET");
    expect(await compute().leaseCompute(caller, "sprites", use("cx-b"))).toMatchObject({ ok: false, error: "not_found" });
    expect(await compute().leaseCompute(person(), "sprites", use("cx-a"))).toMatchObject({ ok: false, error: "not_found" });
    expect(await compute().leaseCompute(caller, "freestyle", use("cx-a"))).toMatchObject({ ok: false, error: "not_found" });
    value(await compute().disconnectCompute(other, "sprites", "cx-a"));
    expect((await compute().leaseCompute(caller, "sprites", use("cx-a"))).ok).toBe(true);
  });

  it("is stored sealed, and a candidate nobody commits is deleted", async () => {
    const caller = person();
    value(await compute().putComputeKey(caller, "sprites", "plain-SECRET"));
    await runInDurableObject(computeStub(env, caller.userId, "sprites"), async (object, state) => {
      const dump = JSON.stringify(state.storage.sql.exec("SELECT * FROM credentials").toArray());
      expect(dump).not.toContain("SECRET");
      state.storage.sql.exec("UPDATE credentials SET created_at = ?", Date.now() - CANDIDATE_TTL_MS - 1);
      await object.alarm!();
      expect(state.storage.sql.exec("SELECT * FROM credentials").toArray()).toEqual([]);
    });
  });
});

describe("who may reach it", () => {
  it("refuses a runner on every method", async () => {
    const { caller, connectionId } = await (boatOauth(), connected());
    const runner = runnerCaller(caller.userId, "cloud-1");
    const c = compute();
    for (const result of [
      await c.leaseCompute(runner, "boat", use(connectionId)),
      await c.leaseCompute(runner, "boat", cleanup(connectionId)),
      await c.putComputeKey(runner, "boat", "k"),
      await c.startComputeFlow(runner, "boat", { redirectUri: REDIRECT, who: "x" }),
      await c.computeFlow(runner, "a".repeat(22)),
      await c.commitCompute(runner, "boat", { credentialId: "x", connectionId: "y" }),
      await c.disconnectCompute(runner, "boat", connectionId)
    ]) {
      expect(result).toMatchObject({ ok: false, error: "forbidden" });
    }
  });

  it("stays out of grants, authorize, accounts and status", async () => {
    const { userId, caller, device } = await setup();
    const { credentialId } = value(await compute().putComputeKey(caller, "boat", "boat_SECRET"));
    value(await compute().commitCompute(caller, "boat", { credentialId, connectionId: "cx-1" }));
    const boat = "boat" as never;
    const status = value(await vault().status(caller));
    expect(status.connections).toEqual([]);
    expect(JSON.stringify(status)).not.toContain("SECRET");
    expect(await vault().authorize(caller, boat, [device.deviceId])).toMatchObject({ ok: false, error: "bad_request" });
    expect(await vault().accounts(caller, boat)).toMatchObject({ ok: false, error: "bad_request" });
    expect(await vault().putCredential(caller, boat, { material: { key: "x" }, authorizedDevices: [] })).toMatchObject({ ok: false });
    expect(await vault().disconnect(caller, boat)).toMatchObject({ ok: false, error: "bad_request" });
    expect(await vault().grant(runnerCaller(userId, device.deviceId), await signedGrant(device, userId, boat))).toMatchObject({
      ok: false,
      error: "bad_request"
    });
  });

  it("the kill switches refuse use and still allow cleanup", async () => {
    boatOauth();
    const { caller, connectionId } = await connected();
    value(await vault().setDisabled(caller, true));
    expect(await compute().leaseCompute(caller, "boat", use(connectionId))).toMatchObject({ ok: false, error: "disabled" });
    expect((await compute().leaseCompute(caller, "boat", cleanup(connectionId))).ok).toBe(true);
    const off = compute({ VAULT_DISABLED: "1" });
    expect(await off.leaseCompute(caller, "boat", use(connectionId))).toMatchObject({ ok: false, error: "disabled", status: 503 });
    expect((await off.leaseCompute(caller, "boat", cleanup(connectionId))).ok).toBe(true);
    expect(await off.putComputeKey(caller, "boat", "k")).toMatchObject({ ok: false, error: "disabled" });
    expect((await off.disconnectCompute(caller, "boat", connectionId)).ok).toBe(true);
  });
});

describe("browser sign-in", () => {
  it("asks for PKCE and Boat's scopes, and exchanges the code once", async () => {
    const boat = boatOauth();
    const { caller, start, url, state, consent, code } = await signIn();
    expect(url.origin + url.pathname).toBe("https://boat.dev/api/boat/oauth2/authorize");
    expect(Object.fromEntries(url.searchParams)).toMatchObject({
      response_type: "code",
      client_id: "boatapp_test",
      redirect_uri: REDIRECT,
      scope: BOAT.scopes.join(" "),
      code_challenge_method: "S256"
    });
    expect(consent).toMatchObject({ provider: "boat", who: "ada@example.com" });
    expect(value(await compute().computeFlow(caller, start.flowId))).toEqual({ state: "pending" });
    // Showing the page exchanges nothing.
    expect(boat.calls).toEqual([]);

    const finish = { provider: "boat" as const, state, code, confirm: consent.confirm };
    const [first, second] = await Promise.all([compute().finishComputeFlow(finish), compute().finishComputeFlow(finish)]);
    const done = value(first.ok ? first : second);
    expect([first.ok, second.ok].filter(Boolean)).toHaveLength(1);
    expect(done).toMatchObject({ userId: caller.userId, orgId: caller.orgId, provider: "boat", missing: [], returnTo: "https://app.test/x" });
    expect(JSON.stringify(done)).not.toContain("SECRET");
    expect(boat.calls).toHaveLength(1);
    const sent = fields(boat.calls[0]!);
    expect(sent).toMatchObject({ grant_type: "authorization_code", code, redirect_uri: REDIRECT, client_secret: "app-secret" });
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(sent.code_verifier!)));
    expect(btoa(String.fromCharCode(...digest)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "")).toBe(
      url.searchParams.get("code_challenge")
    );

    expect(value(await compute().computeFlow(caller, start.flowId))).toEqual({ state: "pending" });
    value(await compute().settleComputeFlow({ provider: "boat", state }));
    expect(value(await compute().computeFlow(caller, start.flowId))).toEqual({ state: "connected" });
    expect(await compute().finishComputeFlow(finish)).toMatchObject({ ok: false });
  });

  it("needs the page's token, for the code the page was shown with", async () => {
    const boat = boatOauth();
    const { state, consent, code } = await signIn();
    const finish = (more: object) => compute().finishComputeFlow({ provider: "boat", state, code, confirm: consent.confirm, ...more });
    expect(await finish({ confirm: "guess" })).toMatchObject({ ok: false });
    expect(await finish({ code: "someone-elses-code" })).toMatchObject({ ok: false });
    expect(await finish({ provider: "railway" })).toMatchObject({ ok: false });
    expect(await finish({ state: state.slice(0, 22) + "A".repeat(22) })).toMatchObject({ ok: false });
    expect(await finish({ state: "short" })).toMatchObject({ ok: false });
    expect(boat.calls).toEqual([]);
    expect((await finish({})).ok).toBe(true);
  });

  it("belongs to the person and organization that started it", async () => {
    const { caller, start } = await signIn();
    expect(await compute().computeFlow(person(), start.flowId)).toMatchObject({ ok: false, error: "not_found" });
    expect(await compute().computeFlow({ ...caller, orgId: "org_other" }, start.flowId)).toMatchObject({ ok: false, error: "not_found" });
  });

  it("expires, and a refusal ends it with words for the app", async () => {
    const boat = boatOauth();
    const denied = await signIn();
    value(await compute().settleComputeFlow({ provider: "boat", state: denied.state, error: "You didn’t allow it." }));
    expect(value(await compute().computeFlow(denied.caller, denied.start.flowId))).toEqual({ state: "failed", error: "You didn’t allow it." });
    expect(await compute().describeComputeFlow({ provider: "boat", state: denied.state, code: "c" })).toMatchObject({ ok: false });

    const late = await signIn();
    // A flow can't be called connected before its code was exchanged.
    expect(await compute().settleComputeFlow({ provider: "boat", state: late.state })).toMatchObject({ ok: false });
    vi.spyOn(Date, "now").mockReturnValue(Date.now() + FLOW_TTL_MS + 1);
    expect(
      await compute().finishComputeFlow({ provider: "boat", state: late.state, code: late.code, confirm: late.consent.confirm })
    ).toMatchObject({ ok: false, error: "stale" });
    expect(value(await compute().computeFlow(late.caller, late.start.flowId))).toMatchObject({ state: "failed" });
    expect(boat.calls).toEqual([]);
  });

  it("names the scopes the person left out", async () => {
    mockUpstream({
      [BOAT.tokenUrl]: () => json({ access_token: "boat_x", expires_in: 3600, refresh_token: "boatrt_x", scope: "account.read sandbox.create" })
    });
    const { state, code, consent } = await signIn();
    const done = value(await compute().finishComputeFlow({ provider: "boat", state, code, confirm: consent.confirm }));
    expect(done.missing).toEqual(BOAT.scopes.filter((s) => s !== "account.read" && s !== "sandbox.create"));
  });

  it("is only offered with an OAuth client configured", async () => {
    vi.mocked(BOAT.client).mockReturnValue(undefined);
    expect(value(await compute().computeSignIns())).toEqual(["fake"]);
    expect(await compute().startComputeFlow(person(), "boat", { redirectUri: REDIRECT, who: "x" })).toMatchObject({ ok: false, error: "unavailable" });
    expect(await compute().startComputeFlow(person(), "sprites", { redirectUri: REDIRECT, who: "x" })).toMatchObject({ ok: false, error: "unavailable" });
  });
});

describe("rotating refresh tokens", () => {
  it("refreshes once for any number of leases, and stores the new token first", async () => {
    const boat = boatOauth(60, 3600, 3600); // the first has less than the 5 minutes a lease promises
    const { caller, connectionId } = await connected();
    const leases = await Promise.all(Array.from({ length: 8 }, () => compute().leaseCompute(caller, "boat", use(connectionId))));
    expect(new Set(leases.map((l) => value(l).token))).toEqual(new Set(["boat_SECRET_2"]));
    expect(boat.calls.map((c) => fields(c).grant_type)).toEqual(["authorization_code", "refresh_token"]);
    // The next one uses the refresh token the last one answered.
    const fresh = use(connectionId, { fresh: true });
    expect(value(await compute().leaseCompute(caller, "boat", fresh)).token).toBe("boat_SECRET_3");
    expect(fields(boat.calls.at(-1)!).refresh_token).toBe("boatrt_SECRET_2");
  });

  it("a 401 gets one new token, whoever asks first", async () => {
    const boat = boatOauth();
    const { caller, connectionId } = await connected();
    const first = value(await compute().leaseCompute(caller, "boat", use(connectionId)));
    expect(first.expiresAt! - Date.now()).toBeGreaterThan(5 * 60_000);
    const fresh = use(connectionId, { fresh: true, generation: first.generation });
    const a = value(await compute().leaseCompute(caller, "boat", fresh));
    // A second step refused with the same old token gets the new one, and
    // doesn't end the first step's.
    const b = value(await compute().leaseCompute(caller, "boat", fresh));
    expect(a.token).toBe("boat_SECRET_2");
    expect(b.token).toBe(a.token);
    expect(boat.calls).toHaveLength(2);
  });

  it("retries a lost answer with the same refresh token", async () => {
    let refreshes = 0;
    const upstream = mockUpstream({
      [BOAT.tokenUrl]: (call) => {
        if (fields(call).grant_type === "refresh_token" && ++refreshes === 1) throw new Error("connection reset");
        return json({ access_token: `boat_${refreshes}`, expires_in: 60, refresh_token: `boatrt_${refreshes}` });
      }
    });
    const { caller, connectionId } = await connected();
    expect(value(await compute().leaseCompute(caller, "boat", use(connectionId))).token).toBe("boat_2");
    expect(upstream.calls.slice(1).map((c) => fields(c).refresh_token)).toEqual(["boatrt_0", "boatrt_0"]);
  });

  it("an ended connection says so and is not tried again", async () => {
    const boat = boatOauth(60);
    const { caller, connectionId } = await connected();
    boat.end();
    expect(await compute().leaseCompute(caller, "boat", use(connectionId))).toMatchObject({ ok: false, error: "needs_reconnect" });
    const calls = boat.calls.length;
    expect(await compute().leaseCompute(caller, "boat", cleanup(connectionId))).toMatchObject({ ok: false, error: "needs_reconnect" });
    expect(boat.calls).toHaveLength(calls);
    // Signing in again revives the same connection.
    const again = await signIn(caller, "code-2");
    boat.calls.length = 0;
    const done = await compute().finishComputeFlow({ provider: "boat", state: again.state, code: "code-2", confirm: again.consent.confirm });
    value(await compute().commitCompute(caller, "boat", { credentialId: value(done).credentialId, connectionId }));
    // The same account's earlier tokens aren't revoked under the new ones.
    expect(boat.count(BOAT.revokeUrl!)).toBe(0);
  });

  it("disconnecting deletes the credential, revokes it and stops leases", async () => {
    const boat = boatOauth();
    const { caller, connectionId } = await connected();
    value(await compute().disconnectCompute(caller, "boat", connectionId));
    expect(boat.calls.filter((c) => c.url === BOAT.revokeUrl).map((c) => fields(c).token)).toEqual(["boatrt_SECRET_1"]);
    expect(await compute().leaseCompute(caller, "boat", cleanup(connectionId))).toMatchObject({ ok: false, error: "not_found" });
    value(await compute().disconnectCompute(caller, "boat", connectionId));
  });

  it("never revokes a sign-in that another organization's connection lives on", async () => {
    const boat = boatOauth();
    const revoked = () => boat.calls.filter((c) => c.url === BOAT.revokeUrl).map((c) => fields(c).token);
    const caller = person();
    const other = { ...caller, orgId: "org_other" };
    await connected(caller, "cx-1", "ada", "code-1");
    await connected(other, "cx-2", "ada", "code-2");
    // Another account takes its place in one organization: ada stays in the other.
    await connected(caller, "cx-3", "bob", "code-3");
    expect(revoked()).toEqual([]);
    expect((await compute().leaseCompute(other, "boat", use("cx-2"))).ok).toBe(true);
    // Nobody else is bob, so his goes.
    value(await compute().disconnectCompute(caller, "boat", "cx-3"));
    expect(revoked()).toEqual(["boatrt_SECRET_3"]);
    // The last of ada's.
    await connected(other, "cx-4", "cat", "code-4");
    expect(revoked()).toEqual(["boatrt_SECRET_3", "boatrt_SECRET_2"]);
  });

  it("a refresh that lost its connection keeps a sign-in shared with another organization", async () => {
    let release = () => {};
    const held = new Promise<void>((resolve) => (release = resolve));
    let n = 0;
    const upstream = mockUpstream({
      [BOAT.tokenUrl]: async (call) => {
        if (fields(call).grant_type === "refresh_token") await held;
        return json({ access_token: `boat_${++n}`, expires_in: n === 1 ? 60 : 3600, refresh_token: `boatrt_${n}` });
      },
      [BOAT.revokeUrl!]: () => json({})
    });
    const caller = person();
    await connected(caller, "cx-1", "ada", "code-1");
    await connected({ ...caller, orgId: "org_other" }, "cx-2", "ada", "code-2");
    const lease = compute().leaseCompute(caller, "boat", use("cx-1"));
    await new Promise((resolve) => setTimeout(resolve, 20));
    // Replaced while its refresh is out: the new tokens have no row to go to.
    await connected(caller, "cx-3", "bob", "code-3");
    release();
    await lease;
    expect(upstream.count(BOAT.revokeUrl!)).toBe(0);
  });

  it("disconnecting during a refresh leaves no live token behind", async () => {
    let release = () => {};
    const held = new Promise<void>((resolve) => (release = resolve));
    const revoked: string[] = [];
    mockUpstream({
      [BOAT.tokenUrl]: async (call) => {
        if (fields(call).grant_type !== "refresh_token") return json({ access_token: "boat_1", expires_in: 60, refresh_token: "boatrt_1" });
        await held;
        return json({ access_token: "boat_2", expires_in: 60, refresh_token: "boatrt_2" });
      },
      [BOAT.revokeUrl!]: (call) => {
        revoked.push(fields(call).token ?? "");
        return json({});
      }
    });
    const { caller, connectionId } = await connected();
    const lease = compute().leaseCompute(caller, "boat", use(connectionId));
    await new Promise((resolve) => setTimeout(resolve, 20));
    const gone = compute().disconnectCompute(caller, "boat", connectionId);
    await new Promise((resolve) => setTimeout(resolve, 20));
    release();
    await lease;
    value(await gone);
    expect(revoked).toContain("boatrt_2");
  });

  it("writes no secret to the log, the audit or an error", async () => {
    const seen: string[] = [];
    for (const level of ["log", "warn", "error"] as const) {
      vi.spyOn(console, level).mockImplementation((...args) => void seen.push(args.join(" ")));
    }
    const boat = boatOauth(60);
    const { caller, connectionId } = await connected();
    await compute().leaseCompute(caller, "boat", use(connectionId));
    boat.end();
    const failed = await compute().leaseCompute(caller, "boat", use(connectionId, { fresh: true }));
    await compute().disconnectCompute(caller, "boat", connectionId);
    const audit = await runInDurableObject(devicesStub(env, caller.userId), (_object, state) =>
      state.storage.sql.exec("SELECT * FROM audit").toArray()
    );
    expect(audit.map((row) => row.event)).toContain("compute_connect");
    expect(JSON.stringify([seen, failed, audit])).not.toContain("SECRET");
  });
});
