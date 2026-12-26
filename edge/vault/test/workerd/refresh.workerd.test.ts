/**
 * The one-refresh-in-flight gate (account.ts), exercised through GitHub: since
 * subscription logins left the vault, its user tokens are the only stored
 * credential that refreshes. A grant reaches the refresh path before the
 * installation lookup, so `Authorization` on that lookup shows which user
 * token the grant was built from.
 */
import { env } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import { accountStub } from "../../src/names";
import { DEVICE_GRANT_TYPE, GITHUB_DEVICE_CODE_URL, GITHUB_TOKEN_URL, GITHUB_USER_URL } from "../../src/providers/github";
import { enroll, grantFor, json, mockUpstream, setup, signedGrant, value, vault, type UpstreamCall } from "./helpers";

afterEach(() => vi.restoreAllMocks());

const REPO = "octocat/app";
const INSTALLATIONS = "https://api.github.com/user/installations?per_page=100";

const form = (call: UpstreamCall) => Object.fromEntries(new URLSearchParams(call.body));
const isRefresh = (call: UpstreamCall) => call.url === GITHUB_TOKEN_URL && form(call).grant_type === "refresh_token";

/** A device-flow token answer: `expiresInSecs` of life, refreshable. */
const userToken = (accessToken: string, expiresInSecs: number, refreshToken = `ghr_${crypto.randomUUID()}`) => ({
  access_token: accessToken,
  expires_in: expiresInSecs,
  refresh_token: refreshToken,
  refresh_token_expires_in: 15_897_600
});

/**
 * Upstream for one test: the device flow answers with the queued `connects`
 * (one per sign-in), a refresh goes to `refresh`, and the App is installed on
 * octocat. Each installation token is unique, so the repo-token cache never
 * hides which user token a grant used.
 */
const upstreamWith = (
  connects: Record<string, unknown>[],
  refresh: (call: UpstreamCall) => Response | Promise<Response> = () => {
    throw new Error("unexpected refresh");
  }
) =>
  mockUpstream({
    [GITHUB_DEVICE_CODE_URL]: () =>
      json({ device_code: "dc", user_code: "ABCD-EFGH", verification_uri: "https://github.com/login/device", expires_in: 900, interval: 5 }),
    [GITHUB_TOKEN_URL]: (call) => {
      if (form(call).grant_type === DEVICE_GRANT_TYPE) return json(connects.shift());
      return refresh(call);
    },
    [GITHUB_USER_URL]: () => json({ login: "octocat" }),
    [INSTALLATIONS]: () => json({ installations: [{ id: 1, account: { login: "octocat" }, suspended_at: null }] }),
    "https://api.github.com/app/installations/1/access_tokens": () =>
      json({ token: `ghs_${crypto.randomUUID()}`, expires_at: new Date(Date.now() + 60 * 60_000).toISOString() }, 201)
  });

type Upstream = ReturnType<typeof mockUpstream>;

const connect = async (caller: Parameters<ReturnType<typeof vault>["githubDeviceStart"]>[0], devices: string[]) => {
  const start = value(await vault().githubDeviceStart(caller, devices));
  expect(value(await vault().githubDevicePoll(caller, start.flowId)).state).toBe("connected");
};

/** The user token each installation lookup carried, in order. */
const lookupTokens = (upstream: Upstream) =>
  upstream.calls
    .filter((call) => call.url === INSTALLATIONS)
    .map((call) => new Headers(call.init?.headers).get("authorization"));

const refreshes = (upstream: Upstream) => upstream.calls.filter(isRefresh);

const storedGeneration = (userId: string) =>
  runInDurableObject(accountStub(env, userId, "github"), (_instance, state) =>
    state.storage.sql.exec<{ generation: number }>("SELECT generation FROM accounts").toArray()[0]?.generation
  );

const githubGrant = async (caller: Parameters<ReturnType<typeof vault>["grant"]>[0], device: Parameters<typeof signedGrant>[0], userId: string) =>
  grantFor(caller, await signedGrant(device, userId, "github", undefined, REPO));

describe("refresh gate (GitHub user tokens)", () => {
  it("does not refresh a token with more than ten minutes left", async () => {
    const { userId, caller, device } = await setup();
    const upstream = upstreamWith([userToken("ghu_long", 8 * 3600)]);
    await connect(caller, [device.deviceId]);
    expect(value(await githubGrant(caller, device, userId))).toMatchObject({ generation: 1, account: "octocat" });
    expect(refreshes(upstream)).toHaveLength(0);
    expect(lookupTokens(upstream)).toEqual(["Bearer ghu_long"]);
  });

  it("two concurrent grants share exactly ONE upstream refresh", async () => {
    const { userId, caller, device } = await setup();
    const cloud = await enroll(caller, "cloud");
    let release!: () => void;
    const held = new Promise<void>((resolve) => (release = resolve));
    const upstream = upstreamWith([userToken("ghu_short", 300, "ghr_first")], async () => {
      await held;
      return json(userToken("ghu_fresh", 8 * 3600, "ghr_rotated"));
    });
    await connect(caller, [device.deviceId, cloud.deviceId]);

    const first = githubGrant(caller, device, userId);
    await vi.waitFor(() => expect(refreshes(upstream)).toHaveLength(1));
    let secondSettled = false;
    const second = githubGrant(caller, cloud, userId).finally(() => (secondSettled = true));
    // The second grant reaches the account object and parks on the in-flight
    // refresh instead of starting its own.
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(secondSettled).toBe(false);
    expect(refreshes(upstream)).toHaveLength(1);

    release();
    const [a, b] = (await Promise.all([first, second])).map(value);
    expect(refreshes(upstream)).toHaveLength(1);
    expect(a).toMatchObject({ generation: 2 });
    expect(b).toMatchObject({ generation: 2 });
    expect(await storedGeneration(userId)).toBe(2);
    expect(form(refreshes(upstream)[0]!)).toMatchObject({ grant_type: "refresh_token", refresh_token: "ghr_first" });
    expect(lookupTokens(upstream)).toEqual(["Bearer ghu_fresh", "Bearer ghu_fresh"]);

    // The rotated token is good for hours: no refresh now.
    expect(value(await githubGrant(caller, device, userId)).generation).toBe(2);
    expect(refreshes(upstream)).toHaveLength(1);
  });

  it("bad_refresh_token marks the account needs_reconnect and stops issuing", async () => {
    const { userId, caller, device } = await setup();
    const upstream = upstreamWith([userToken("ghu_short", 300), userToken("ghu_again", 8 * 3600)], () =>
      json({ error: "bad_refresh_token" })
    );
    await connect(caller, [device.deviceId]);
    expect(await githubGrant(caller, device, userId)).toMatchObject({ ok: false, error: "needs_reconnect", status: 409 });
    expect(await githubGrant(caller, device, userId)).toMatchObject({ ok: false, error: "needs_reconnect" });
    expect(refreshes(upstream)).toHaveLength(1);
    const status = value(await vault().status(caller));
    expect(status.connections.find((c) => c.provider === "github")?.status).toBe("needsReconnect");
    expect(await storedGeneration(userId)).toBe(1);

    // Reconnecting (the device flow again, same login) clears it.
    await connect(caller, [device.deviceId]);
    expect(value(await githubGrant(caller, device, userId)).generation).toBe(2);
  });

  it("a 401 from the token endpoint is also a reconnect", async () => {
    const { userId, caller, device } = await setup();
    upstreamWith([userToken("ghu_short", 300)], () => new Response("", { status: 401 }));
    await connect(caller, [device.deviceId]);
    expect(await githubGrant(caller, device, userId)).toMatchObject({ ok: false, error: "needs_reconnect" });
  });

  it("a 503 keeps the generation and uses the still-valid token", async () => {
    const { userId, caller, device } = await setup();
    const upstream = upstreamWith([userToken("ghu_short", 300)], () => new Response("upstream down", { status: 503 }));
    await connect(caller, [device.deviceId]);
    expect(value(await githubGrant(caller, device, userId))).toMatchObject({ generation: 1 });
    expect(await storedGeneration(userId)).toBe(1);
    // Backoff: an immediate re-grant uses the same token without hammering upstream.
    value(await githubGrant(caller, device, userId));
    expect(refreshes(upstream)).toHaveLength(1);
    expect(lookupTokens(upstream)).toEqual(["Bearer ghu_short", "Bearer ghu_short"]);
    const status = value(await vault().status(caller));
    expect(status.connections.find((c) => c.provider === "github")?.status).toBe("connected");
  });

  it("a 503 with an already-expired token is an upstream error", async () => {
    const { userId, caller, device } = await setup();
    upstreamWith([userToken("ghu_dead", 1)], () => new Response("upstream down", { status: 503 }));
    await connect(caller, [device.deviceId]);
    await new Promise((resolve) => setTimeout(resolve, 1100));
    expect(await githubGrant(caller, device, userId)).toMatchObject({ ok: false, error: "upstream", status: 502 });
  });

  it("a network failure is transient too", async () => {
    const { userId, caller, device } = await setup();
    const upstream = upstreamWith([userToken("ghu_short", 300)], () => {
      throw new TypeError("connection reset");
    });
    await connect(caller, [device.deviceId]);
    expect(value(await githubGrant(caller, device, userId))).toMatchObject({ generation: 1 });
    expect(lookupTokens(upstream)).toEqual(["Bearer ghu_short"]);
  });

  it("a sign-in landing mid-refresh wins over the refreshed token", async () => {
    const { userId, caller, device } = await setup();
    let release!: () => void;
    const held = new Promise<void>((resolve) => (release = resolve));
    const upstream = upstreamWith([userToken("ghu_short", 300), userToken("ghu_signed_in", 8 * 3600)], async () => {
      await held;
      return json(userToken("ghu_from_refresh", 8 * 3600));
    });
    await connect(caller, [device.deviceId]);
    const pending = githubGrant(caller, device, userId);
    await vi.waitFor(() => expect(refreshes(upstream)).toHaveLength(1));
    await connect(caller, [device.deviceId]);
    release();
    expect(value(await pending)).toMatchObject({ generation: 2 });
    expect(await storedGeneration(userId)).toBe(2);
    expect(lookupTokens(upstream)).toEqual(["Bearer ghu_signed_in"]);
  });
});
