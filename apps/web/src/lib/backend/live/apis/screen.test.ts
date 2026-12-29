// The screen API against a scripted app server: what goes to /api/edge, and how the
// edge's answers read.

import { describe, expect, test } from "bun:test";
import { FakeClock } from "../../../protocol/testing";
import { staticTokenSource } from "../../../protocol/token";
import { BackendError } from "../../backend";
import { Core } from "../core";
import type { LiveApiDeps } from "./deps";
import { EDGE_NEEDS_UPDATE, parseComputer, parsePage, screen } from "./screen";

const ORG = "org_01ABC";
const CC = "cc-3f6c1f0e-9d2b-4c8a-8f55-0123456789ab";
const STREAM = "https://sb1-desktop.on.boat.dev/stream.html?theme=dark&overlay=0#token=s3cret";

interface Seen {
  url: string;
  method: string;
  headers: Record<string, string>;
  body: unknown;
}

type Reply = { status: number; body?: unknown } | Error;

function rig(replies: (req: Seen) => Reply, opts: { tokens?: boolean } = {}) {
  const seen: Seen[] = [];
  const fetch = (async (input: string, init: RequestInit = {}) => {
    const req: Seen = { url: String(input), method: init.method ?? "GET", headers: { ...(init.headers as Record<string, string>) }, body: init.body ? JSON.parse(String(init.body)) : undefined };
    seen.push(req);
    const reply = replies(req);
    if (reply instanceof Error) throw reply;
    return new Response(reply.body === undefined ? null : JSON.stringify(reply.body), { status: reply.status, headers: { "content-type": "application/json" } });
  }) as unknown as typeof globalThis.fetch;
  const clock = new FakeClock();
  const core = new Core({
    fetch,
    clock,
    ...(opts.tokens ? { tokens: staticTokenSource({ accessToken: "tok", edgeHttp: "http://edge.test", edgeWs: "ws://edge.test", user: { id: "u", email: "u@x" }, org: { id: ORG, name: "Org" } }) } : {}),
  });
  if (!opts.tokens) core.auth.set({ status: "signedIn", user: { id: "u", email: "u@x" }, org: { id: ORG, name: "Org" } });
  const api = screen({ core } as unknown as LiveApiDeps);
  return { api, seen, clock };
}

const row = (state: string) => ({ id: CC, name: "Cloud computer", state, machine: "large", createdAt: 1, deviceId: "dev-1", version: "0.5.0", sandbox: { provider: "boat", id: "sb1" } });

describe("screen API (live)", () => {
  test("asks the edge through the proxy, with the app header and nothing of its own", async () => {
    const { api, seen } = rig((req) => (req.method === "GET" ? { status: 200, body: { computers: [row("ready")], limit: 2 } } : { status: 200, body: { view: "desktop", url: STREAM, expiresAt: 9 } }));
    const list = await api.refresh();
    expect(list).toEqual([{ id: CC, name: "Cloud computer", state: "ready", machine: "large", createdAt: 1, deviceId: "dev-1", version: "0.5.0", error: undefined, failedAction: undefined, address: undefined }]);
    expect(seen[0]).toMatchObject({ url: `/api/edge/cloud/${ORG}/computers`, method: "GET", headers: { "x-halterio-app": "1" } });

    expect(await api.page(CC, "desktop", "light")).toEqual({ kind: "page", url: STREAM, expiresAt: 9 });
    expect(seen[1]).toMatchObject({ url: `/api/edge/cloud/${ORG}/computers/${CC}/screen`, method: "POST", body: { view: "desktop", theme: "light" } });
    expect(seen[1]!.headers["content-type"]).toBe("application/json");
    expect(seen[1]!.headers.authorization).toBeUndefined();
  });

  test("with a token source of its own (the rig) it calls the edge directly with the bearer", async () => {
    const { api, seen } = rig(() => ({ status: 200, body: { view: "browser", pending: true } }), { tokens: true });
    expect(await api.page(CC, "browser", "dark")).toEqual({ kind: "pending" });
    expect(seen[0]).toMatchObject({ url: `http://edge.test/cloud/${ORG}/computers/${CC}/screen`, headers: { authorization: "Bearer tok" } });
  });

  test("Start goes to the edge and reads the list again", async () => {
    const { api, seen } = rig((req) => (req.method === "GET" ? { status: 200, body: { computers: [row("starting")] } } : { status: 200, body: row("starting") }));
    await api.start(CC);
    expect(seen[0]).toMatchObject({ url: `/api/edge/cloud/${ORG}/computers/${CC}/start`, method: "POST" });
    await Promise.resolve();
    expect(seen.some((s) => s.method === "GET")).toBe(true);
  });

  const failures: [string, Reply, RegExp | string][] = [
    ["an older edge without the route", { status: 404, body: { error: "not_found", message: "Not found." } }, `Couldn’t show the Cloud computer’s desktop. ${EDGE_NEEDS_UPDATE}`],
    ["a computer that left the account", { status: 404, body: { error: "unknown_computer", message: "No such Cloud computer." } }, "This Cloud computer isn’t on your account any more."],
    ["the host's own failure", { status: 502, body: { error: "screen_failed", message: "Boat couldn't prepare the stream." } }, "Couldn’t show the Cloud computer’s desktop. Boat couldn’t prepare the stream."],
    ["the proxy can't reach the edge", { status: 502, body: { error: "unreachable", message: "x" } }, /Halterio’s servers can’t be reached/],
    ["a missing desktop permission", { status: 502, body: { error: "screen_failed", message: "Cloud isn't configured to show the screen of sandboxes (the Boat API key lacks desktop)." } }, /lacks desktop/],
    ["signed out", { status: 401, body: { error: "signed_out" } }, /Sign in and try again/],
    ["the network", new TypeError("Failed to fetch"), /Halterio’s servers can’t be reached/],
    ["a page that isn't https", { status: 200, body: { view: "desktop", url: "http://x.on.boat.dev/s", expiresAt: 1 } }, /without a secure address/],
  ];
  test.each(failures)("%s reads as a sentence, never as the raw reply", async (_, reply, message) => {
    const { api } = rig(() => reply);
    const error = await api.page(CC, "desktop", "dark").then(
      () => undefined,
      (e: unknown) => e,
    );
    expect(error).toBeInstanceOf(BackendError);
    const m = (error as BackendError).message;
    if (typeof message === "string") expect(m).toBe(message);
    else expect(m).toMatch(message);
    expect(m).not.toContain("s3cret");
    expect(m).not.toContain("HTTP");
  });

  test("a link for the Cloud browser goes to the edge whole; an older edge says it can't yet", async () => {
    const link = "http://localhost:5173/a?b=1#c";
    const { api, seen } = rig(() => ({ status: 200, body: { ok: true } }));
    await api.open(CC, link);
    expect(seen[0]).toMatchObject({ url: `/api/edge/cloud/${ORG}/computers/${CC}/open`, method: "POST", body: { url: link } });
    const message = async (reply: Reply) => ((await rig(() => reply).api.open(CC, link).catch((e: unknown) => e)) as BackendError).message;
    expect(await message({ status: 404, body: { error: "not_found", message: "Not found." } })).toBe("Couldn’t open the link in the Cloud browser. Halterio’s servers can’t open links there yet. They need an update.");
    expect(await message({ status: 409, body: { error: "browser_not_ready", message: "The Cloud browser isn't running yet. Open it, then try again." } })).toBe("Couldn’t open the link in the Cloud browser. The Cloud browser isn’t running yet. Open it, then try again.");
  });

  test("a stopped computer's refusal keeps its code for the surface (not_ready)", async () => {
    const { api } = rig(() => ({ status: 409, body: { error: "not_ready", message: "Start this Cloud computer first." } }));
    const error = (await api.page(CC, "desktop", "dark").catch((e: unknown) => e)) as BackendError;
    expect(error.raw).toContain("not_ready");
    expect(error.message).toBe("Couldn’t show the Cloud computer’s desktop. Start this Cloud computer first.");
  });

  test("the list is read when watched, and again only while a computer is between states", async () => {
    let state = "starting";
    const { api, seen, clock } = rig(() => ({ status: 200, body: { computers: [row(state)] } }));
    const stop = api.computers.subscribe(() => undefined);
    await clock.advance(0);
    expect(seen.length).toBe(1);
    await clock.advance(3_000);
    expect(seen.length).toBe(2);
    state = "ready";
    await clock.advance(3_000);
    expect(seen.length).toBe(3);
    // Idle: nothing polls (listing makes the edge ask the host).
    await clock.advance(10 * 60_000);
    expect(seen.length).toBe(3);
    expect(api.computers.get()).toMatchObject({ status: "ready" });
    stop();
  });

  test("a pane that mounts again within a minute uses the list it has", async () => {
    const { api, seen, clock } = rig(() => ({ status: 200, body: { computers: [row("ready")] } }));
    let stop = api.computers.subscribe(() => undefined);
    await clock.advance(0);
    stop();
    await clock.advance(5_000);
    stop = api.computers.subscribe(() => undefined);
    await clock.advance(0);
    expect(seen.length).toBe(1);
    stop();
    await clock.advance(60_000);
    stop = api.computers.subscribe(() => undefined);
    await clock.advance(0);
    expect(seen.length).toBe(2);
    stop();
  });

  test("a failed list keeps the last one", async () => {
    let fail = false;
    const { api } = rig(() => (fail ? { status: 503, body: { error: "unavailable", message: "Cloud is temporarily unavailable; try again." } } : { status: 200, body: { computers: [row("ready")] } }));
    await api.refresh();
    fail = true;
    await api.refresh().catch(() => undefined);
    const now = api.computers.get();
    expect(now.status).toBe("error");
    expect(now.data?.length).toBe(1);
  });
});

test("an account without Cloud, or with no cloud provider connected, has no Cloud computers; other failures leave the list unknown", async () => {
  const off = rig(() => ({ status: 404, body: { error: "not_found", message: "Cloud isn't available for this account." } }));
  expect(await off.api.refresh()).toEqual([]);
  expect(off.api.computers.get()).toEqual({ status: "ready", data: [] });
  const unconnected = rig(() => ({ status: 503, body: { error: "unavailable", message: "Connect a cloud provider first.", reason: "provider_not_connected" } }));
  expect(await unconnected.api.refresh()).toEqual([]);
  const down = rig(() => ({ status: 503, body: { error: "unavailable", message: "Cloud is temporarily unavailable; try again." } }));
  await expect(down.api.refresh()).rejects.toBeInstanceOf(BackendError);
  expect(down.api.computers.get()).toMatchObject({ status: "error", data: undefined });
});

test("parsePage and parseComputer accept only what they expect", () => {
  expect(parsePage({ view: "browser", pending: true })).toEqual({ kind: "pending" });
  expect(parsePage({ url: STREAM })).toEqual({ kind: "page", url: STREAM, expiresAt: 0 });
  expect(parsePage({ url: "javascript:alert(1)" })).toBeUndefined();
  expect(parsePage(null)).toBeUndefined();
  expect(parseComputer({ id: CC })).toBeUndefined();
  expect(parseComputer({ id: CC, state: "ready", deviceId: 4 })).toMatchObject({ id: CC, state: "ready", deviceId: undefined, name: "Cloud computer" });
  // Since when a stopped one is stopped (HC5); anything but a number is dropped.
  expect(parseComputer({ id: CC, state: "stopped", stoppedAt: 1_790_000_000_000 })?.stoppedAt).toBe(1_790_000_000_000);
  expect(parseComputer({ id: CC, state: "stopped", stoppedAt: "yesterday" })).not.toHaveProperty("stoppedAt");
});
