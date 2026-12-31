// The app server against a fake edge and AuthKit.
//   cd apps/web && bun test server

import { afterAll, beforeAll, beforeEach, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { createApp } from "../app";
import { loadConfig } from "../config";
import { seal, unseal } from "../session";
import { startFakeEdge, type Call } from "./fake-edge";

const SECRET = "test-secret-0123456789";
const ROOT = path.resolve(import.meta.dir, "../..");
const edge = startFakeEdge();
const dist = mkdtempSync(path.join(tmpdir(), "halterio-app-dist-"));

mkdirSync(path.join(dist, "assets"));
mkdirSync(path.join(dist, "fonts"));
writeFileSync(path.join(dist, "index.html"), `<!doctype html><html><head><title>Halterio</title><script type="module" src="/assets/app-abc123.js"></script></head><body><div id="root"></div>${" ".repeat(400)}</body></html>`);
writeFileSync(path.join(dist, "assets/app-abc123.js"), `console.log("app");\n${"// padding\n".repeat(200)}`);
writeFileSync(path.join(dist, "favicon.ico"), new Uint8Array([0, 0, 1, 0]));
writeFileSync(path.join(dist, "fonts/HankenGrotesk-Regular.woff2"), new Uint8Array([1, 2, 3, 4]));
writeFileSync(path.join(dist, "robots.txt"), "User-agent: *\nDisallow: /\n");

interface Site {
  url: string;
  stop(): void;
}

/** An app server in this process, on its own port. */
const startApp = (env: Record<string, string> = {}): Site => {
  for (let attempt = 0; ; attempt++) {
    const port = 20000 + Math.floor(Math.random() * 20000);
    const url = `http://localhost:${port}`;
    const app = createApp(loadConfig({ PORT: String(port), SITE_URL: url, EDGE_URL: edge.url, WORKOS_API_BASE: edge.url, WORKOS_CLIENT_ID: "client_test", SESSION_SECRET: SECRET, DIST_DIR: dist, ...env }, ROOT));
    try {
      const server = Bun.serve({ port, fetch: (request) => app.fetch(request) });
      return { url, stop: () => void server.stop(true) };
    } catch (err) {
      if (attempt > 5) throw err;
    }
  }
};

let site: Site;
beforeAll(() => {
  site = startApp();
});
afterAll(() => {
  site.stop();
  edge.server.stop(true);
  rmSync(dist, { recursive: true, force: true });
});

const setState = (s: Record<string, unknown>) => fetch(`${edge.url}/__state`, { method: "POST", body: JSON.stringify(s) });
const edgeLog = async () => (await (await fetch(`${edge.url}/__calls`)).json()) as { calls: Call[]; refreshCalls: number; refreshRejected: number };
const edgeCalls = async () => (await edgeLog()).calls;

beforeEach(async () => {
  await setState({
    orgs: [{ organizationId: "org_one", name: "Personal" }],
    tokenTtlS: 300,
    signInUrl: "https://boat.dev/oauth/authorize?state=s1",
    refreshDelayMs: 0,
    refreshStatus: 0,
    devAuth: false,
    refuseOrg: "",
    noSignOut: false,
    resetCalls: true,
  });
});

const APP = { "x-halterio-app": "1" };

/** A browser: cookies, no automatic redirects. */
class Browser {
  jar = new Map<string, string>();
  /** The attributes of every cookie set, by name. */
  flags = new Map<string, string[]>();
  constructor(readonly base = site.url) {}

  clone(): Browser {
    const copy = new Browser(this.base);
    copy.jar = new Map(this.jar);
    return copy;
  }
  async go(url: string, init: RequestInit = {}): Promise<Response> {
    const headers = new Headers(init.headers);
    if (this.jar.size) headers.set("cookie", [...this.jar].map(([k, v]) => `${k}=${v}`).join("; "));
    const res = await fetch(url.startsWith("http") ? url : `${this.base}${url}`, { ...init, headers, redirect: "manual" });
    for (const c of res.headers.getSetCookie()) {
      const [pair, ...attrs] = c.split(";");
      const [name, value] = [pair!.slice(0, pair!.indexOf("=")), pair!.slice(pair!.indexOf("=") + 1)];
      this.flags.set(name, attrs.map((a) => a.trim()));
      if (attrs.some((a) => a.trim() === "Max-Age=0")) this.jar.delete(name);
      else this.jar.set(name, value);
    }
    return res;
  }
  /** A same-origin fetch from the app. */
  api(url: string, init: RequestInit = {}) {
    return this.go(url, { ...init, headers: { ...APP, ...(init.method && init.method !== "GET" ? { origin: this.base } : {}), ...(init.headers as Record<string, string> | undefined) } });
  }
  post(url: string, body: unknown, headers: Record<string, string> = {}) {
    return this.api(url, { method: "POST", body: JSON.stringify(body), headers: { "content-type": "application/json", ...headers } });
  }
  async session() {
    return (await (await this.api("/api/session")).json()) as Record<string, any>;
  }
  async token() {
    const res = await this.api("/api/token");
    return { status: res.status, body: (await res.json()) as Record<string, any> };
  }
  /** Sign in through AuthKit; answers where the server sent the browser. */
  async signIn(next?: string) {
    const start = await this.go(`/auth/sign-in${next === undefined ? "" : `?next=${encodeURIComponent(next)}`}`);
    expect(start.status).toBe(302);
    const authorize = new URL(start.headers.get("location")!);
    const back = await fetch(authorize, { redirect: "manual" });
    const callback = await this.go(back.headers.get("location")!);
    return { status: callback.status, location: callback.headers.get("location"), authorize };
  }
}

const claimsOf = (token: string) => JSON.parse(Buffer.from(token.split(".")[1]!, "base64url").toString()) as { exp: number; org_id?: string };

describe("sign-in", () => {
  test("signed out", async () => {
    const b = new Browser();
    expect(await b.session()).toEqual({ signedIn: false, signInAvailable: true });
    const token = await b.token();
    expect(token.status).toBe(401);
    expect(token.body).toEqual({ error: "signed_out", message: "Sign in first." });
  });

  test("signs in through AuthKit and returns to next", async () => {
    const b = new Browser();
    const done = await b.signIn("/s/abc?x=1");
    expect(done.authorize.origin).toBe(edge.url);
    expect(done.authorize.pathname).toBe("/user_management/authorize");
    expect(done.authorize.searchParams.get("redirect_uri")).toBe(`${site.url}/auth/callback`);
    expect(done.authorize.searchParams.get("provider")).toBe("authkit");
    expect(done.authorize.searchParams.get("client_id")).toBe("client_test");
    expect(done.authorize.searchParams.get("response_type")).toBe("code");
    expect(done.authorize.searchParams.get("state")!.length).toBeGreaterThanOrEqual(32);
    expect(done.authorize.searchParams.has("screen_hint")).toBe(false);
    // PKCE: the browser saw the hash of what the server then sent the edge.
    const exchange = (await edgeCalls()).findLast((c) => c.path === "/auth/exchange")!;
    const { codeVerifier } = (typeof exchange.body === "string" ? JSON.parse(exchange.body) : exchange.body) as { codeVerifier: string };
    expect(done.authorize.searchParams.get("code_challenge_method")).toBe("S256");
    expect(done.authorize.searchParams.get("code_challenge")).toBe(new Bun.CryptoHasher("sha256").update(codeVerifier).digest("base64url"));
    expect({ status: done.status, location: done.location }).toEqual({ status: 303, location: "/s/abc?x=1" });
    expect(b.jar.has("halterio_app")).toBe(true);
    expect(b.jar.has("halterio_app_signin")).toBe(false);

    expect(await b.session()).toEqual({
      signedIn: true,
      user: { id: "user_1", email: "ada@example.com", name: "Ada" },
      org: { id: "org_one", name: "Personal" },
      edgeHttp: edge.url,
      edgeWs: edge.url.replace("http", "ws"),
      authMode: "workos",
    });
    // /api/session with a workspace never talks to the edge.
    const before = (await edgeCalls()).length;
    await b.session();
    expect((await edgeCalls()).length).toBe(before);
  });

  test("sign-up asks AuthKit for its sign-up screen", async () => {
    const start = await new Browser().go("/auth/sign-in?screen=sign-up");
    expect(new URL(start.headers.get("location")!).searchParams.get("screen_hint")).toBe("sign-up");
  });

  test("cookie flags on http localhost", async () => {
    const b = new Browser();
    await b.go("/auth/sign-in");
    expect(b.flags.get("halterio_app_signin")).toEqual(["Path=/", "HttpOnly", "SameSite=Lax", "Max-Age=600"]);
    await b.signIn();
    const flags = b.flags.get("halterio_app")!;
    expect(flags.slice(0, 3)).toEqual(["Path=/", "HttpOnly", "SameSite=Lax"]);
    const maxAge = Number(flags[3]!.replace("Max-Age=", ""));
    expect(maxAge).toBeGreaterThan(30 * 86_400 - 60);
    expect(maxAge).toBeLessThanOrEqual(30 * 86_400);
    expect(flags).toHaveLength(4);
  });

  test("cookie flags on https: __Host-, Secure, no Domain", async () => {
    const app = createApp(loadConfig({ SITE_URL: "https://app.halterio.com", EDGE_URL: edge.url, WORKOS_API_BASE: edge.url, SESSION_SECRET: SECRET, DIST_DIR: dist }, ROOT));
    const start = await app.fetch(new Request("https://app.halterio.com/auth/sign-in"));
    const pending = start.headers.getSetCookie()[0]!;
    expect(pending).toMatch(/^__Host-halterio_app_signin=v1\.[\w-]+\.[\w-]+; Path=\/; HttpOnly; SameSite=Lax; Max-Age=600; Secure$/);
    const state = new URL(start.headers.get("location")!).searchParams.get("state")!;
    const callback = await app.fetch(new Request(`https://app.halterio.com/auth/callback?code=code_ok&state=${state}`, { headers: { cookie: pending.split(";")[0]! } }));
    expect(callback.headers.get("location")).toBe("/");
    const cookies = callback.headers.getSetCookie();
    const session = cookies.find((c) => c.startsWith("__Host-halterio_app="))!;
    expect(session).toMatch(/^__Host-halterio_app=v1\.[\w-]+\.[\w-]+; Path=\/; HttpOnly; SameSite=Lax; Max-Age=\d+; Secure$/);
    expect(cookies.join("\n")).not.toMatch(/domain=/i);
    expect(cookies.some((c) => c.startsWith("__Host-halterio_app_signin=; ") && c.includes("Max-Age=0"))).toBe(true);
    expect(callback.headers.get("strict-transport-security")).toBe("max-age=31536000; includeSubDomains");
    // The website's cookie key can't open the app's cookie.
    expect(await unseal(SECRET, "session", session.split(";")[0]!.split("=")[1])).toMatchObject({ gen: 0, user: { id: "user_1" } });
  });

  test("the callback checks its state", async () => {
    const b = new Browser();
    const none = await b.go("/auth/callback?code=code_ok&state=forged");
    expect(none.headers.get("location")).toBe("/?error=expired");

    await b.go("/auth/sign-in");
    const forged = await b.go("/auth/callback?code=code_ok&state=forged");
    expect(forged.headers.get("location")).toBe("/?error=expired");
    expect(b.jar.has("halterio_app")).toBe(false);
    expect(b.jar.has("halterio_app_signin")).toBe(false);

    const verifier = "v".repeat(43);
    // A pending cookie older than ten minutes, and one without a PKCE verifier.
    b.jar.set("halterio_app_signin", await seal(SECRET, "pending", { state: "s", next: "/", at: Date.now() - 11 * 60_000, verifier }));
    expect((await b.go("/auth/callback?code=code_ok&state=s")).headers.get("location")).toBe("/?error=expired");
    b.jar.set("halterio_app_signin", await seal(SECRET, "pending", { state: "s", next: "/", at: Date.now() }));
    expect((await b.go("/auth/callback?code=code_ok&state=s")).headers.get("location")).toBe("/?error=expired");

    // AuthKit reported an error, or sent no code.
    b.jar.set("halterio_app_signin", await seal(SECRET, "pending", { state: "s", next: "/", at: Date.now(), verifier }));
    expect((await b.go("/auth/callback?error=access_denied&state=s")).headers.get("location")).toBe("/?error=denied");

    // The edge refuses the code.
    b.jar.set("halterio_app_signin", await seal(SECRET, "pending", { state: "s", next: "/", at: Date.now(), verifier }));
    expect((await b.go("/auth/callback?code=wrong&state=s")).headers.get("location")).toBe("/?error=signin");
    expect((await b.session()).signedIn).toBe(false);
  });

  test("next stays on this site", async () => {
    const pendingNext = async (next: string) => {
      const b = new Browser();
      await b.go(`/auth/sign-in?next=${encodeURIComponent(next)}`);
      return (await unseal<{ next: string }>(SECRET, "pending", b.jar.get("halterio_app_signin")))?.next;
    };
    for (const bad of ["//evil.example", "/\\evil", "https://evil.example/", "/auth/sign-out", "/api/token", "evil", "/a b", `/${"x".repeat(600)}`]) {
      expect(await pendingNext(bad)).toBe("/");
    }
    expect(await pendingNext("/c/abc?x=1")).toBe("/c/abc?x=1");
    expect(await pendingNext("/s/3f6c?demo=1&demoSpeed=0")).toBe("/s/3f6c?demo=1&demoSpeed=0");
  });

  test("a cookie sealed with another secret, or edited, reads as signed out", async () => {
    const b = new Browser();
    await b.signIn();
    const good = b.jar.get("halterio_app")!;
    b.jar.set("halterio_app", await seal("other-secret", "session", { sid: "x", gen: 0, user: { id: "x", email: "x" }, accessToken: "a", refreshToken: "r", signedInAt: Date.now() }));
    expect((await b.session()).signedIn).toBe(false);
    b.jar.set("halterio_app", `${good.slice(0, -4)}AAAA`);
    expect((await b.session()).signedIn).toBe(false);
    // An expired session (31 days old).
    b.jar.set("halterio_app", await seal(SECRET, "session", { sid: "x", gen: 0, user: { id: "x", email: "x" }, accessToken: "a", refreshToken: "r", signedInAt: Date.now() - 31 * 86_400_000 }));
    expect((await b.session()).signedIn).toBe(false);
  });

  test("one workspace: the session is scoped to it at once", async () => {
    const b = new Browser();
    await b.signIn();
    const refreshes = (await edgeCalls()).filter((c) => c.path === "/auth/refresh");
    expect(refreshes).toHaveLength(1);
    expect((refreshes[0]!.body as { organizationId: string }).organizationId).toBe("org_one");
    const token = await b.token();
    expect(claimsOf(token.body.accessToken).org_id).toBe("org_one");
  });

  test("no workspace yet: name one", async () => {
    await setState({ orgs: [] });
    const b = new Browser();
    await b.signIn();
    expect(await b.session()).toMatchObject({ signedIn: true, org: null, orgs: [], authMode: "workos" });
    const none = await b.token();
    expect(none.status).toBe(409);
    expect(none.body).toEqual({ error: "no_workspace", message: "Pick a workspace first." });
    expect((await b.api("/api/edge/cloud/org_one")).status).toBe(409);

    const blank = await b.post("/api/workspace", { name: "  " });
    expect(blank.status).toBe(400);
    expect(await blank.json()).toEqual({ error: "bad_request", message: "Pick a workspace, or name a new one (1–80 characters)." });
    expect((await b.post("/api/workspace", { name: "x".repeat(81) })).status).toBe(400);
    expect((await b.api("/api/workspace", { method: "POST", body: "not json" })).status).toBe(400);

    const created = await b.post("/api/workspace", { name: "  Ada’s  " });
    expect(created.status).toBe(200);
    const { org } = (await created.json()) as { org: { id: string; name: string } };
    expect(org.name).toBe("Ada’s");
    expect(await b.session()).toMatchObject({ signedIn: true, org });
    const token = await b.token();
    expect(token.status).toBe(200);
    expect(claimsOf(token.body.accessToken).org_id).toBe(org.id);
  });

  test("several workspaces: pick one of them only, and it is remembered", async () => {
    await setState({ orgs: [{ organizationId: "org_a", name: "A" }, { organizationId: "org_b", name: "B" }] });
    const b = new Browser();
    await b.signIn();
    expect((await b.session()).orgs).toEqual([{ id: "org_a", name: "A" }, { id: "org_b", name: "B" }]);

    const other = await b.post("/api/workspace", { organizationId: "org_zzz" });
    expect(other.status).toBe(403);
    expect(((await other.json()) as { error: string }).error).toBe("not_a_member");
    expect((await b.post("/api/workspace", { organizationId: "../x" })).status).toBe(400);

    const picked = await b.post("/api/workspace", { organizationId: "org_b" });
    expect(picked.status).toBe(200);
    expect(await picked.json()).toEqual({ org: { id: "org_b", name: "B" } });
    expect((await b.session()).org).toEqual({ id: "org_b", name: "B" });
    expect(claimsOf((await b.token()).body.accessToken).org_id).toBe("org_b");
    expect(await (await b.api("/api/workspaces")).json()).toEqual({ orgs: [{ id: "org_a", name: "A" }, { id: "org_b", name: "B" }], current: "org_b" });

    // Switch, then sign out and in again: the last workspace is chosen without asking.
    expect((await b.post("/api/workspace", { organizationId: "org_a" })).status).toBe(200);
    expect(claimsOf((await b.token()).body.accessToken).org_id).toBe("org_a");
    await b.api("/auth/sign-out", { method: "POST" });
    expect((await b.session()).signedIn).toBe(false);
    await b.signIn();
    expect((await b.session()).org).toEqual({ id: "org_a", name: "A" });
  });

  test("a workspace the edge refuses leaves the session as it was", async () => {
    await setState({ orgs: [{ organizationId: "org_a", name: "A" }, { organizationId: "org_b", name: "B" }] });
    const b = new Browser();
    await b.signIn();
    await b.post("/api/workspace", { organizationId: "org_a" });
    // Membership ends between the list and the refresh.
    await setState({ refuseOrg: "org_b" });
    expect((await b.post("/api/workspace", { organizationId: "org_b" })).status).toBe(403);
    expect((await b.session()).org).toEqual({ id: "org_a", name: "A" });
    expect((await b.token()).status).toBe(200);
  });

  test("sign-out clears the cookie and ends the session; cross-site is refused", async () => {
    const b = new Browser();
    await b.signIn();
    const stolen = b.clone();

    expect((await b.go("/auth/sign-out", { method: "POST", headers: { origin: "https://evil.example" } })).status).toBe(403);
    expect((await b.go("/auth/sign-out", { method: "POST" })).status).toBe(403);
    expect((await b.go("/auth/sign-out")).status).toBe(405);
    expect((await b.session()).signedIn).toBe(true);

    const out = await b.api("/auth/sign-out", { method: "POST" });
    expect(out.status).toBe(204);
    expect(b.jar.has("halterio_app")).toBe(false);
    expect(await b.session()).toEqual({ signedIn: false, signInAvailable: true });

    // A copy of the cookie made before signing out is dead too.
    expect((await stolen.session()).signedIn).toBe(false);
    expect((await stolen.token()).status).toBe(401);

    // A form post (no app header, Sec-Fetch-Site instead of Origin) goes home.
    const again = new Browser();
    await again.signIn();
    const form = await again.go("/auth/sign-out", { method: "POST", headers: { "sec-fetch-site": "same-origin" } });
    expect(form.status).toBe(303);
    expect(form.headers.get("location")).toBe("/");
    expect(again.jar.has("halterio_app")).toBe(false);
  });

  test.each([
    ["ends the sign-in", false],
    ["spends the refresh token on an edge that can't end sign-ins", true],
  ])("sign-out %s: a copied cookie stays dead after a restart", async (_what, noSignOut) => {
    await setState({ tokenTtlS: 30, noSignOut });
    const b = new Browser();
    await b.signIn();
    await setState({ resetCalls: true });
    const stolen = b.clone();
    expect((await b.api("/auth/sign-out", { method: "POST" })).status).toBe(204);
    // It runs in the background; give it a moment.
    const last = noSignOut ? "/auth/refresh" : "/auth/sign-out";
    for (let i = 0; i < 20 && !(await edgeCalls()).some((c) => c.path === last); i++) await Bun.sleep(25);
    expect((await edgeCalls()).map((c) => c.path)).toEqual(noSignOut ? ["/auth/sign-out", "/auth/refresh"] : ["/auth/sign-out"]);

    // A new server process has no memory of the sign-out (deploy, restart).
    const restarted = startApp();
    try {
      const replay = stolen.clone();
      (replay as { base: string }).base = restarted.url;
      const token = await replay.token();
      expect(token.status).toBe(401);
      expect(replay.jar.has("halterio_app")).toBe(false);
    } finally {
      restarted.stop();
    }
  });

  test("a refresh on the wire during sign-out does not bring the session back", async () => {
    await setState({ tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    await setState({ tokenTtlS: 300, refreshDelayMs: 200, resetCalls: true });
    const pending = b.clone().token();
    await Bun.sleep(50);
    expect((await b.api("/auth/sign-out", { method: "POST" })).status).toBe(204);
    const late = await pending;
    expect(late.status).toBe(401);
    // Only the refresh that was already on the wire: nothing hands out a new pair,
    // and the pair it brought is what ends the sign-in.
    expect((await edgeLog()).refreshCalls).toBe(1);
    for (let i = 0; i < 20 && !(await edgeCalls()).some((c) => c.path === "/auth/sign-out"); i++) await Bun.sleep(25);
    expect((await edgeCalls()).filter((c) => c.path === "/auth/sign-out")).toHaveLength(1);
    expect((await b.session()).signedIn).toBe(false);
  });

  test("without a secret sign-in is off", async () => {
    const off = startApp({ SESSION_SECRET: "" });
    try {
      const b = new Browser(off.url);
      expect(await b.session()).toEqual({ signedIn: false, signInAvailable: false });
      const token = await b.token();
      expect(token.status).toBe(503);
      expect(token.body).toEqual({ error: "unavailable", message: "Sign-in isn’t set up on this server." });
      const start = await b.go("/auth/sign-in");
      expect(start.status).toBe(302);
      expect(start.headers.get("location")).toBe("/?error=unavailable");
      expect((await b.go("/")).status).toBe(200);
    } finally {
      off.stop();
    }
  });
});

describe("token", () => {
  test("the documented shape", async () => {
    const b = new Browser();
    await b.signIn();
    const res = await b.api("/api/token");
    expect(res.status).toBe(200);
    expect(res.headers.get("cache-control")).toBe("no-store");
    const body = (await res.json()) as Record<string, any>;
    expect(Object.keys(body).sort()).toEqual(["accessToken", "edgeHttp", "edgeWs", "expiresAt", "org", "user"]);
    const claims = claimsOf(body.accessToken);
    expect(body.expiresAt).toBe(claims.exp * 1000);
    expect(body.org).toEqual({ id: "org_one", name: "Personal" });
    expect(claims.org_id).toBe(body.org.id);
    expect(body.user).toEqual({ id: "user_1", email: "ada@example.com", name: "Ada" });
    expect(body.edgeHttp).toBe(edge.url);
    expect(body.edgeWs).toBe(edge.url.replace("http://", "ws://"));
    // A fresh token is reused, not refreshed.
    const before = (await edgeLog()).refreshCalls;
    expect((await b.token()).body.accessToken).toBe(body.accessToken);
    expect((await edgeLog()).refreshCalls).toBe(before);
  });

  test("refreshes a token with under two minutes left and keeps the workspace", async () => {
    await setState({ tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    const before = b.jar.get("halterio_app");
    await setState({ tokenTtlS: 300, resetCalls: true });
    const token = await b.token();
    expect(token.status).toBe(200);
    expect(token.body.expiresAt - Date.now()).toBeGreaterThan(120_000);
    expect(b.jar.get("halterio_app")).not.toBe(before);
    const refreshes = (await edgeCalls()).filter((c) => c.path === "/auth/refresh");
    expect(refreshes).toHaveLength(1);
    expect((refreshes[0]!.body as { organizationId: string }).organizationId).toBe("org_one");
    expect((await b.session()).org.id).toBe("org_one");
  });

  test("single-flight: twenty parallel calls near expiry use one refresh", async () => {
    await setState({ tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    await setState({ tokenTtlS: 300, refreshDelayMs: 200, resetCalls: true });
    const answers = await Promise.all(Array.from({ length: 20 }, () => b.clone().token()));
    expect(answers.map((a) => a.status)).toEqual(Array(20).fill(200));
    expect(new Set(answers.map((a) => a.body.accessToken)).size).toBe(1);
    const log = await edgeLog();
    expect(log.refreshCalls).toBe(1);
    expect(log.refreshRejected).toBe(0);
  });

  test("a stale cookie after a refresh still works and is replaced", async () => {
    await setState({ tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    const old = b.clone();
    await setState({ tokenTtlS: 300, resetCalls: true });
    const first = await b.token();
    expect((await edgeLog()).refreshCalls).toBe(1);

    const staleBefore = old.jar.get("halterio_app");
    const second = await old.token();
    expect(second.status).toBe(200);
    expect(second.body.accessToken).toBe(first.body.accessToken);
    const log = await edgeLog();
    expect(log.refreshCalls).toBe(1);
    expect(log.refreshRejected).toBe(0);
    expect(old.jar.get("halterio_app")).not.toBe(staleBefore);
    // The replacement is the rotated session, generation 1.
    expect(await unseal<{ gen: number }>(SECRET, "session", old.jar.get("halterio_app"))).toMatchObject({ gen: 1 });
    // /api/session hands a stale cookie its replacement too.
    const third = b.clone();
    third.jar.set("halterio_app", staleBefore!);
    await third.session();
    expect(await unseal<{ gen: number }>(SECRET, "session", third.jar.get("halterio_app"))).toMatchObject({ gen: 1 });
  });

  test("a workspace switch and parallel token calls share the slot", async () => {
    await setState({ orgs: [{ organizationId: "org_a", name: "A" }, { organizationId: "org_b", name: "B" }], tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    await b.post("/api/workspace", { organizationId: "org_a" });
    await setState({ refreshDelayMs: 150, resetCalls: true });
    const [switched, ...tokens] = await Promise.all([b.clone().post("/api/workspace", { organizationId: "org_b" }), ...Array.from({ length: 8 }, () => b.clone().token())]);
    expect(switched!.status).toBe(200);
    expect(tokens.map((t) => t.status)).toEqual(Array(8).fill(200));
    expect((await edgeLog()).refreshRejected).toBe(0);
  });

  test("a revoked session signs out and clears the cookie", async () => {
    await setState({ tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    await setState({ revoke: true });
    const token = await b.token();
    expect(token.status).toBe(401);
    expect(token.body).toEqual({ error: "signed_out", message: "Your session ended. Sign in again." });
    expect(b.jar.has("halterio_app")).toBe(false);
    expect(b.flags.get("halterio_app")).toContain("Max-Age=0");
  });

  test("a revoked session without a workspace reads as expired", async () => {
    await setState({ orgs: [], tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    await setState({ revoke: true });
    expect(await b.session()).toEqual({ signedIn: false, signInAvailable: true, expired: true });
    expect(b.jar.has("halterio_app")).toBe(false);
  });

  test("the edge down on refresh is a 502 and the session is kept", async () => {
    await setState({ tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    const cookie = b.jar.get("halterio_app");
    await setState({ refreshStatus: 500 });
    const token = await b.token();
    expect(token.status).toBe(502);
    expect(b.jar.get("halterio_app")).toBe(cookie!);
    await setState({ refreshStatus: 0, tokenTtlS: 300 });
    expect((await b.token()).status).toBe(200);
  });

  test("an unreachable edge is a 502 with the sentence to show", async () => {
    const down = startApp({ EDGE_URL: "http://127.0.0.1:9" });
    try {
      const b = new Browser(down.url);
      b.jar.set("halterio_app", await seal(SECRET, "session", { sid: "sid1", gen: 0, user: { id: "u", email: "u@x" }, org: { id: "org_one", name: "P" }, accessToken: "x.e30.y", refreshToken: "rt", signedInAt: Date.now() }));
      const token = await b.token();
      expect(token.status).toBe(502);
      expect(token.body).toEqual({ error: "unreachable", message: "Halterio’s servers can’t be reached. Try again in a minute." });
      expect(b.jar.has("halterio_app")).toBe(true);
    } finally {
      down.stop();
    }
  });

  test("needs the app header; state-changing calls need this origin", async () => {
    const b = new Browser();
    await b.signIn();
    for (const path of ["/api/token", "/api/session", "/api/workspaces", "/api/edge/cloud/org_one"]) {
      const res = await b.go(path);
      expect(res.status).toBe(403);
      expect(await res.json()).toEqual({ error: "forbidden", message: "Cross-site request." });
    }
    expect((await b.post("/api/workspace", { organizationId: "org_one" }, { origin: "https://evil.example" })).status).toBe(403);
    expect((await b.go("/api/workspace", { method: "POST", headers: APP, body: "{}" })).status).toBe(403);
    expect((await b.post("/api/edge/cloud/org_one/computers", {}, { origin: "https://evil.example" })).status).toBe(403);
    expect((await b.go("/api/edge/device/d1/nudge", { method: "POST", headers: APP, body: "{}" })).status).toBe(403);
    // Sec-Fetch-Site stands in when a browser sends no Origin.
    expect((await b.go("/api/edge/device/d1/nudge", { method: "POST", headers: { ...APP, "sec-fetch-site": "same-origin", "content-type": "application/json" }, body: `{"chatId":"c1"}` })).status).toBe(200);
  });

  test("no CORS: no allow-origin anywhere, OPTIONS is 405", async () => {
    const b = new Browser();
    await b.signIn();
    for (const path of ["/api/token", "/api/session", "/api/edge/cloud/org_one/computers", "/", "/assets/app-abc123.js", "/healthz"]) {
      const res = await b.api(path, { headers: { origin: "https://evil.example" } });
      expect([...res.headers.keys()].filter((k) => k.startsWith("access-control-"))).toEqual([]);
    }
    for (const path of ["/api/token", "/api/edge/cloud/org_one", "/auth/sign-out", "/"]) {
      const res = await b.go(path, { method: "OPTIONS", headers: { origin: "https://evil.example", "access-control-request-method": "GET", "access-control-request-headers": "x-halterio-app" } });
      expect(res.status).toBe(405);
      expect(res.headers.get("access-control-allow-origin")).toBeNull();
    }
  });

  test("unknown routes and wrong methods", async () => {
    const b = new Browser();
    expect((await b.api("/api/nope")).status).toBe(404);
    expect((await b.api("/api")).status).toBe(404);
    expect((await b.go("/auth/nope")).status).toBe(404);
    expect((await b.api("/auth/dev", { method: "POST" })).status).toBe(404);
    expect((await b.api("/api/token", { method: "POST" })).status).toBe(405);
    expect((await b.api("/api/workspace")).status).toBe(405);
    expect((await b.api("/auth/callback", { method: "POST" })).status).toBe(405);
    const res = await b.api("/api/nope");
    expect(await res.json()).toEqual({ error: "not_found", message: "Not found." });
  });
});

describe("edge proxy", () => {
  const signedIn = async () => {
    const b = new Browser();
    await b.signIn();
    await setState({ resetCalls: true });
    return b;
  };

  test("passes status and body through with the bearer and nothing else", async () => {
    const b = await signedIn();
    const token = (await b.token()).body.accessToken as string;
    const res = await b.api("/api/edge/cloud/org_one/computers", { headers: { accept: "application/json", "x-secret": "nope", "user-agent": "TestBrowser/1" } });
    expect(res.status).toBe(200);
    expect(res.headers.get("content-type")).toContain("application/json");
    expect(res.headers.get("cache-control")).toBe("no-store");
    expect(res.headers.get("x-content-type-options")).toBe("nosniff");
    // The edge's cookies and CORS headers stop here.
    expect(res.headers.getSetCookie()).toEqual([]);
    expect(res.headers.get("access-control-allow-origin")).toBeNull();
    expect(await res.json()).toEqual({ computers: [{ id: "cc-00000000-0000-4000-8000-000000000001", state: "ready" }], limit: 1 });

    const call = (await edgeCalls()).at(-1)!;
    expect(call).toMatchObject({ method: "GET", path: "/cloud/org_one/computers", auth: `Bearer ${token}` });
    expect(call.headers.cookie).toBeUndefined();
    expect(call.headers["x-secret"]).toBeUndefined();
    expect(call.headers["x-halterio-app"]).toBeUndefined();
    expect(call.headers.origin).toBeUndefined();
    expect(call.headers.accept).toBe("application/json");
    expect(call.headers["user-agent"] ?? "").not.toContain("TestBrowser");
  });

  test("forwards JSON bodies, edge statuses and edge errors", async () => {
    const b = await signedIn();
    const created = await b.post("/api/edge/cloud/org_one/computers", { machine: "large" });
    expect(created.status).toBe(201);
    expect((await edgeCalls()).at(-1)).toMatchObject({ method: "POST", path: "/cloud/org_one/computers", body: { machine: "large" } });
    expect((await edgeCalls()).at(-1)!.headers["content-type"]).toBe("application/json");

    const pair = await b.post("/api/edge/cloud/org_one/computers/cc-00000000-0000-4000-8000-000000000001/pair", { name: "Halterio" });
    expect(await pair.json()).toEqual({ link: "halterio://pair?secret=s3cret", address: "cc.on.boat.dev:443", name: "Halterio" });

    const removed = await b.api("/api/edge/cloud/org_one/computers/cc-00000000-0000-4000-8000-000000000001", { method: "DELETE" });
    expect(removed.status).toBe(204);
    expect(await removed.text()).toBe("");

    expect(await (await b.api("/api/edge/cloud/org_one")).json()).toMatchObject({ state: "on", available: true });
    expect(await (await b.api("/api/edge/vault/org_one")).json()).toEqual({ enabled: true, credentials: [] });
    const put = await b.api("/api/edge/vault/org_one/credentials/anthropic-key", { method: "PUT", body: JSON.stringify({ material: { key: "sk-ant" }, authorizedDevices: [] }), headers: { "content-type": "application/json" } });
    expect(put.status).toBe(200);
    expect((await edgeCalls()).at(-1)).toMatchObject({ method: "PUT", body: { material: { key: "sk-ant" }, authorizedDevices: [] } });
    expect(await (await b.api("/api/edge/device/dev-1/status")).json()).toEqual({ hostConnected: true, hostSockets: 1 });
    expect(await (await b.post("/api/edge/device/dev-1/nudge", { chatId: "c1" })).json()).toEqual({ delivered: true, queued: true });

    const bad = await b.post("/api/edge/device/dev-1/nudge", {});
    expect(bad.status).toBe(400);
    expect(await bad.json()).toEqual({ error: "bad_chat_id" });
    const none = await b.api("/api/edge/chat2/none/tail");
    expect(none.status).toBe(404);
    expect(await none.json()).toEqual({ error: "not_found" });
  });

  test("only a browser joins the account's devices from here; the edge never sees the rest", async () => {
    const b = await signedIn();
    const entry = { deviceId: "browser-0123456789abcdef", name: "Chrome", platform: "web" };
    await setState({ resetCalls: true });
    for (const body of [{ ...entry, kind: "computer" }, { ...entry, kind: "phone" }, { ...entry, kind: ["browser"] }, entry, null, [], "browser"]) {
      expect((await b.post("/api/edge/account/devices", body)).status).toBe(403);
    }
    const raw = (body?: string) => b.go("/api/edge/account/devices", { method: "POST", headers: { ...APP, origin: b.base, "content-type": "application/json" }, body });
    // The last of two keys counts, here as at the edge.
    for (const body of ["", "{", '{"kind":"browser","kind":"computer"}', undefined]) expect((await raw(body)).status).toBe(403);
    expect(await edgeCalls()).toEqual([]);

    await b.post("/api/edge/account/devices", { ...entry, kind: "browser" });
    expect(await edgeCalls()).toMatchObject([{ method: "POST", path: "/account/devices", body: { ...entry, kind: "browser" } }]);
  });

  test("passes a Cloud computer's screen page through, uncached", async () => {
    const b = await signedIn();
    const cc = "cc-00000000-0000-4000-8000-000000000001";
    const desktop = await b.post(`/api/edge/cloud/org_one/computers/${cc}/screen`, { view: "desktop", theme: "dark" });
    expect(desktop.status).toBe(200);
    expect(desktop.headers.get("cache-control")).toBe("no-store");
    expect(await desktop.json()).toEqual({ view: "desktop", url: "https://sb-1-desktop.on.boat.dev/stream.html?theme=dark&overlay=0#token=s3cret", expiresAt: 1_900_000_000_000 });
    expect((await edgeCalls()).at(-1)).toMatchObject({ method: "POST", path: `/cloud/org_one/computers/${cc}/screen`, body: { view: "desktop", theme: "dark" } });
    // Not ready yet is an answer, not an error.
    expect(await (await b.post(`/api/edge/cloud/org_one/computers/${cc}/screen`, { view: "browser", theme: "light" })).json()).toEqual({ view: "browser", pending: true });
    // The edge's own refusal reaches the page as it is.
    const bad = await b.post(`/api/edge/cloud/org_one/computers/${cc}/screen`, { view: "terminal" });
    expect(bad.status).toBe(400);
    // Only POST, only a Cloud computer id, only this workspace.
    expect((await b.api(`/api/edge/cloud/org_one/computers/${cc}/screen`)).status).toBe(405);
    expect((await b.post("/api/edge/cloud/org_one/computers/not-a-cc/screen", { view: "desktop" })).status).toBe(404);
    expect((await b.post(`/api/edge/cloud/org_other/computers/${cc}/screen`, { view: "desktop" })).status).toBe(403);
  });

  test("forwards only the listed query parameters", async () => {
    const b = await signedIn();
    const left = await b.api("/api/edge/cloud/org_one/providers/boat", { method: "DELETE" });
    expect(left.status).toBe(409);
    expect(await left.json()).toMatchObject({ error: "machines_left", computers: 1, sandboxes: 0 });
    expect((await b.api("/api/edge/cloud/org_one/providers/boat?forget=1&extra=1", { method: "DELETE" })).status).toBe(200);
    expect((await edgeCalls()).at(-1)!.search).toBe("?forget=1");
    await b.api("/api/edge/cloud/org_one/computers?token=abc");
    expect((await edgeCalls()).at(-1)!.search).toBe("");
  });

  test("streams the body: the first part arrives before the edge has sent the rest", async () => {
    const b = await signedIn();
    const sendRest = edge.holdNextTail();
    const res = await b.api("/api/edge/chat2/chat-1/tail");
    const reader = res.body!.getReader();
    const first = await reader.read();
    sendRest();
    let text = new TextDecoder().decode(first.value);
    expect(text.length).toBeGreaterThan(0);
    expect('{"tail":['.startsWith(text)).toBe(true);
    for (;;) {
      const next = await reader.read();
      if (next.done) break;
      text += new TextDecoder().decode(next.value);
    }
    expect(text).toBe('{"tail":["late"]}');
  });

  test("another workspace in the path is refused here; the edge is not called", async () => {
    const b = await signedIn();
    for (const path of ["/api/edge/cloud/org_other/computers", "/api/edge/vault/org_other", "/api/edge/cloud/ORG_ONE"]) {
      const res = await b.api(path);
      expect(res.status).toBe(403);
      expect(await res.json()).toEqual({ error: "forbidden", message: "Wrong workspace." });
    }
    expect(await edgeCalls()).toEqual([]);
  });

  test("paths off the list are 404; the edge is not called", async () => {
    const b = await signedIn();
    const off = [
      ["POST", "/api/edge/registry/org_one/reset"],
      ["GET", "/api/edge/registry/org_one/rows"],
      ["POST", "/api/edge/auth/refresh"],
      ["GET", "/api/edge/auth/orgs"],
      ["GET", "/api/edge/admin/x"],
      ["GET", "/api/edge/device/d1/sidecar/x"],
      ["GET", "/api/edge/device/d1/ws"],
      ["POST", "/api/edge/vault/org_one/grant"],
      ["POST", "/api/edge/vault/org_one/devices/enroll"],
      ["PUT", "/api/edge/vault/org_one/credentials/stripe"],
      ["DELETE", "/api/edge/cloud/org_one/computers/not-a-cc"],
      ["GET", "/api/edge/chat2/c1/rows"],
      ["GET", "/api/edge/"],
      ["GET", "/api/edge/cloud"],
    ] as const;
    for (const [method, path] of off) {
      const res = await b.api(path, { method, ...(method === "GET" ? {} : { body: "{}" }) });
      expect(`${method} ${path} ${res.status}`).toBe(`${method} ${path} 404`);
    }
    expect(await edgeCalls()).toEqual([]);
  });

  test("a listed path with another method is 405; the edge is not called", async () => {
    const b = await signedIn();
    expect((await b.api("/api/edge/device/x/status", { method: "DELETE" })).status).toBe(405);
    expect((await b.api("/api/edge/cloud/org_one/computers", { method: "PUT", body: "{}" })).status).toBe(405);
    expect((await b.api("/api/edge/chat2/c1/tail", { method: "POST", body: "{}" })).status).toBe(405);
    expect(await edgeCalls()).toEqual([]);
  });

  test("traversal and odd encodings are 404; the edge is not called", async () => {
    const b = await signedIn();
    // Sent raw: fetch and URL would resolve the dots before they left this process.
    const raw = async (target: string) => {
      const { hostname, port } = new URL(site.url);
      const cookie = [...b.jar].map(([k, v]) => `${k}=${v}`).join("; ");
      return await new Promise<number>((resolve, reject) => {
        let data = "";
        void Bun.connect({
          hostname,
          port: Number(port),
          socket: {
            open(socket) {
              socket.write(`GET ${target} HTTP/1.1\r\nHost: ${hostname}:${port}\r\nx-halterio-app: 1\r\nCookie: ${cookie}\r\nConnection: close\r\n\r\n`);
            },
            data(socket, chunk) {
              data += chunk.toString();
              const status = /^HTTP\/1\.1 (\d{3})/.exec(data);
              if (status) {
                resolve(Number(status[1]));
                socket.end();
              }
            },
            error: (_socket, err) => reject(err),
            close: () => reject(new Error(`no status line for ${target}`)),
          },
        });
      });
    };
    for (const target of [
      "/api/edge/cloud/org_one/../../auth/refresh",
      "/api/edge/cloud/org_one/%2e%2e/%2e%2e/auth/refresh",
      "/api/edge/cloud/org_one/..%2f..%2fauth%2frefresh",
      "/api/edge/cloud%2forg_one%2fcomputers",
      "/api/edge/cloud/org_one%5ccomputers",
      "/api/edge/cloud//org_one/computers",
      "/api/edge//cloud/org_one/computers",
      "/api/edge/cloud/org_one/computers/",
      "/api/edge/cloud/org_one/computers%00",
      "/api/edge/cloud/org_one/./computers/%zz",
    ]) {
      const status = await raw(target);
      expect(`${target} ${status}`).toBe(`${target} 404`);
    }
    expect(await edgeCalls()).toEqual([]);
  });

  test("a body over 64 KiB is 413", async () => {
    const b = await signedIn();
    const big = await b.post("/api/edge/cloud/org_one/computers", { pad: "x".repeat(65 * 1024) });
    expect(big.status).toBe(413);
    expect(await big.json()).toEqual({ error: "too_large", message: "That request is too large." });
    // Without a content-length to go by.
    const chunks = new ReadableStream<Uint8Array>({
      start(controller) {
        for (let i = 0; i < 70; i++) controller.enqueue(new Uint8Array(1024).fill(120));
        controller.close();
      },
    });
    expect((await b.api("/api/edge/cloud/org_one/computers", { method: "POST", body: chunks, headers: { "content-type": "application/json" } })).status).toBe(413);
    expect(await edgeCalls()).toEqual([]);
    expect((await b.post("/api/edge/cloud/org_one/computers", { pad: "x".repeat(60 * 1024) })).status).toBe(201);
  });

  test("a proxied call near expiry refreshes once, sharing the slot with /api/token", async () => {
    await setState({ tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    await setState({ tokenTtlS: 300, refreshDelayMs: 200, resetCalls: true });
    const [proxied, token, other] = await Promise.all([b.clone().api("/api/edge/cloud/org_one/computers"), b.clone().token(), b.clone().api("/api/edge/vault/org_one")]);
    expect(proxied.status).toBe(200);
    expect(other.status).toBe(200);
    expect(token.status).toBe(200);
    const log = await edgeLog();
    expect(log.refreshCalls).toBe(1);
    expect(log.refreshRejected).toBe(0);
    const bearers = new Set(log.calls.filter((c) => c.path !== "/auth/refresh").map((c) => c.auth));
    expect([...bearers]).toEqual([`Bearer ${token.body.accessToken}`]);
    // The rotated cookie rides the proxied response.
    expect(proxied.headers.getSetCookie().some((c) => c.startsWith("halterio_app="))).toBe(true);
  });

  test("a revoked session is a 401 from the proxy too", async () => {
    await setState({ tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    await setState({ revoke: true, resetCalls: true });
    const res = await b.api("/api/edge/cloud/org_one/computers");
    expect(res.status).toBe(401);
    expect(((await res.json()) as { error: string }).error).toBe("signed_out");
    expect(b.jar.has("halterio_app")).toBe(false);
    expect((await edgeCalls()).filter((c) => c.path.startsWith("/cloud"))).toEqual([]);
  });

  test("a provider's sign-in: the page's returnTo is dropped and only an https page comes back", async () => {
    const b = await signedIn();
    const start = await b.post("/api/edge/cloud/org_one/providers/boat/connect", { returnTo: "https://evil.example/" });
    expect(await start.json()).toEqual({ flowId: "flow-1", url: "https://boat.dev/oauth/authorize?state=s1", intervalSecs: 2, expiresAt: 1_900_000_000_000 });
    expect((await edgeCalls()).at(-1)!.body).toEqual({});
    expect((await b.post("/api/edge/cloud/org_one/providers/boat/connect", [1])).status).toBe(400);

    for (const signInUrl of ["http://boat.dev/oauth/authorize", "javascript:alert(1)", "https://user:pw@boat.dev/"]) {
      await setState({ signInUrl });
      const bad = await b.post("/api/edge/cloud/org_one/providers/boat/connect", {});
      expect(bad.status).toBe(502);
      expect(((await bad.json()) as { error: string }).error).toBe("bad_redirect");
    }
    // This server's edge is on this computer, and so is its fake provider.
    const signInUrl = "http://127.0.0.1:8787/dev/cloud/fake-oauth?state=s1";
    await setState({ signInUrl });
    expect(await (await b.post("/api/edge/cloud/org_one/providers/boat/connect", {})).json()).toMatchObject({ url: signInUrl });
  });

  test("with CLOUD_RETURN=1 a provider's sign-in returns to this app", async () => {
    const returning = startApp({ CLOUD_RETURN: "1" });
    try {
      const b = new Browser(returning.url);
      await b.signIn();
      await b.post("/api/edge/cloud/org_one/providers/boat/connect", { returnTo: "https://evil.example/" });
      expect((await edgeCalls()).at(-1)!.body).toEqual({ returnTo: `${returning.url}/computers` });
    } finally {
      returning.stop();
    }
  });

  test("a provider's key reaches the edge and nothing else: no log line, no answer", async () => {
    const lines: string[] = [];
    const originals = { log: console.log, error: console.error, warn: console.warn, info: console.info };
    for (const name of Object.keys(originals) as (keyof typeof originals)[]) console[name] = (...args: unknown[]) => void lines.push(args.map(String).join(" "));
    const down = startApp({ EDGE_URL: "http://127.0.0.1:9" });
    try {
      const b = await signedIn();
      const put = (browser: Browser, key: string) => browser.api("/api/edge/cloud/org_one/providers/boat", { method: "PUT", body: JSON.stringify({ key }), headers: { "content-type": "application/json" } });
      const kept = await put(b, "boat_s3cret");
      expect(kept.status).toBe(200);
      expect(await kept.text()).not.toContain("s3cret");
      expect((await edgeCalls()).at(-1)!.body).toEqual({ key: "boat_s3cret" });
      const refused = await put(b, "bad");
      expect(refused.status).toBe(400);
      expect(await refused.json()).toEqual({ error: "key_rejected", message: "Boat doesn’t know that key." });
      // The edge is unreachable: the one path that writes a log line.
      const lost = b.clone();
      const res = await fetch(`${down.url}/api/edge/cloud/org_one/providers/boat`, {
        method: "PUT",
        body: JSON.stringify({ key: "boat_s3cret" }),
        headers: { ...APP, origin: down.url, "content-type": "application/json", cookie: [...lost.jar].map(([k, v]) => `${k}=${v}`).join("; ") },
      });
      expect(res.status).toBe(502);
    } finally {
      Object.assign(console, originals);
      down.stop();
    }
    expect(lines.some((line) => line.includes("PUT /cloud/org_one/providers/boat"))).toBe(true);
    expect(lines.join("\n")).not.toContain("s3cret");
  });
});

describe("static files and headers", () => {
  const SHELL_PATHS = ["/", "/c/anything", "/s/3f6c1f0e", "/hive", "/settings/appearance", "/index.html"];

  test("the app shell for every app path, with the CSP, revalidated", async () => {
    for (const path of SHELL_PATHS) {
      const res = await fetch(`${site.url}${path}`);
      expect(res.status).toBe(200);
      expect(res.headers.get("content-type")).toBe("text/html; charset=utf-8");
      expect(res.headers.get("cache-control")).toBe("no-cache");
      expect(await res.text()).toContain('<div id="root">');
    }
  });

  test("the Content-Security-Policy", async () => {
    const res = await fetch(`${site.url}/`);
    const csp = res.headers.get("content-security-policy")!;
    const directive = (name: string) => csp.split("; ").find((d) => d.startsWith(`${name} `))!;
    expect(directive("default-src")).toBe("default-src 'self'");
    expect(directive("script-src")).toBe("script-src 'self'");
    expect(directive("style-src")).toBe("style-src 'self'");
    expect(directive("connect-src")).toBe(`connect-src 'self' ${edge.url} ${edge.url.replace("http", "ws")}`);
    expect(directive("frame-src")).toBe("frame-src https://*.on.boat.dev");
    expect(directive("frame-ancestors")).toBe("frame-ancestors 'none'");
    expect(directive("object-src")).toBe("object-src 'none'");
    expect(directive("base-uri")).toBe("base-uri 'self'");
    expect(directive("form-action")).toBe("form-action 'self'");
    expect(csp).not.toContain("unsafe-eval");
    expect(csp.replace("style-src-attr 'unsafe-inline'", "")).not.toContain("unsafe-inline");

    const prod = createApp(loadConfig({ SESSION_SECRET: SECRET, DIST_DIR: dist }, ROOT));
    expect(prod.csp).toContain("connect-src 'self' https://api.halterio.com wss://api.halterio.com;");
  });

  test("security headers on every kind of response", async () => {
    for (const path of ["/", "/assets/app-abc123.js", "/assets/missing.js", "/api/session", "/auth/sign-in", "/nope.png"]) {
      const res = await fetch(`${site.url}${path}`, { headers: APP, redirect: "manual" });
      expect(res.headers.get("x-content-type-options")).toBe("nosniff");
      expect(res.headers.get("x-frame-options")).toBe("DENY");
      expect(res.headers.get("referrer-policy")).toBe("strict-origin-when-cross-origin");
      expect(res.headers.get("permissions-policy")).toBe("camera=(), microphone=(), geolocation=(), payment=()");
      expect(res.headers.get("cross-origin-opener-policy")).toBe("same-origin");
      expect(res.headers.get("x-robots-tag")).toBe("noindex");
      // http localhost: no HSTS.
      expect(res.headers.get("strict-transport-security")).toBeNull();
      expect(res.headers.get("cross-origin-embedder-policy")).toBeNull();
    }
    for (const path of ["/api/session", "/api/token", "/auth/sign-in"]) {
      const res = await fetch(`${site.url}${path}`, { headers: APP, redirect: "manual" });
      expect(res.headers.get("cache-control")).toBe("no-store");
    }
  });

  test("hashed assets are immutable, compressed, and never the shell when missing", async () => {
    const res = await fetch(`${site.url}/assets/app-abc123.js`, { headers: { "accept-encoding": "identity" } });
    expect(res.status).toBe(200);
    expect(res.headers.get("cache-control")).toBe("public, max-age=31536000, immutable");
    expect(res.headers.get("content-type")).toBe("text/javascript; charset=utf-8");
    expect(res.headers.get("content-encoding")).toBeNull();
    const plain = await res.text();
    expect(plain).toStartWith('console.log("app");');

    for (const coding of ["br", "gzip"]) {
      const packed = await fetch(`${site.url}/assets/app-abc123.js`, { headers: { "accept-encoding": coding }, decompress: false } as RequestInit);
      expect(packed.headers.get("content-encoding")).toBe(coding);
      expect(packed.headers.get("vary")).toBe("accept-encoding");
      const bytes = new Uint8Array(await packed.arrayBuffer());
      expect(bytes.length).toBeLessThan(plain.length / 4);
      expect(Number(packed.headers.get("content-length"))).toBe(bytes.length);
    }
    // Decoded by the client, it is the same file.
    expect(await (await fetch(`${site.url}/assets/app-abc123.js`, { headers: { "accept-encoding": "gzip, br" } })).text()).toBe(plain);
    expect((await fetch(`${site.url}/assets/app-abc123.js`, { headers: { "accept-encoding": "br;q=0, gzip" }, decompress: false } as RequestInit)).headers.get("content-encoding")).toBe("gzip");

    const etag = res.headers.get("etag")!;
    const cached = await fetch(`${site.url}/assets/app-abc123.js`, { headers: { "if-none-match": etag } });
    expect(cached.status).toBe(304);

    const missing = await fetch(`${site.url}/assets/missing.js`);
    expect(missing.status).toBe(404);
    expect(missing.headers.get("content-type")).toBe("text/plain; charset=utf-8");
    expect(missing.headers.get("cache-control")).toBe("no-store");
    expect(await missing.text()).not.toContain("<");
    expect((await fetch(`${site.url}/assets/`)).status).toBe(404);
    expect((await fetch(`${site.url}/assets/nested/chunk`)).status).toBe(404);
  });

  test("other files: fonts and icons cached long, the rest revalidated, unknown extensions 404", async () => {
    expect((await fetch(`${site.url}/fonts/HankenGrotesk-Regular.woff2`)).headers.get("cache-control")).toBe("public, max-age=31536000, immutable");
    expect((await fetch(`${site.url}/fonts/HankenGrotesk-Regular.woff2`)).headers.get("content-type")).toBe("font/woff2");
    expect((await fetch(`${site.url}/favicon.ico`)).headers.get("content-type")).toBe("image/x-icon");
    const robots = await fetch(`${site.url}/robots.txt`);
    expect(robots.headers.get("cache-control")).toBe("public, max-age=0, must-revalidate");
    expect(await robots.text()).toContain("Disallow");
    expect((await fetch(`${site.url}/nope.png`)).status).toBe(404);
    expect((await fetch(`${site.url}/c/file.json`)).status).toBe(404);
  });

  test("HEAD answers headers only; other methods are 405", async () => {
    const head = await fetch(`${site.url}/`, { method: "HEAD" });
    expect(head.status).toBe(200);
    expect(head.headers.get("content-type")).toBe("text/html; charset=utf-8");
    expect(await head.text()).toBe("");
    for (const method of ["POST", "PUT", "DELETE"]) {
      const res = await fetch(`${site.url}/`, { method });
      expect(res.status).toBe(405);
      expect(res.headers.get("allow")).toBe("GET, HEAD");
    }
  });

  test("never serves a file outside the build, nor redirects off-site", async () => {
    const outside = path.join(path.dirname(dist), "halterio-app-secret.txt");
    writeFileSync(outside, "secret");
    try {
      for (const target of ["/..%2fhalterio-app-secret.txt", "/%2e%2e/halterio-app-secret.txt", "/assets/..%2f..%2fhalterio-app-secret.txt"]) {
        const res = await fetch(`${site.url}${target}`);
        expect(await res.text()).not.toBe("secret");
        expect(res.status).toBe(404);
      }
    } finally {
      rmSync(outside, { force: true });
    }
    // Bun reads a //host/path target as a URL of its own; either way nothing points off-site.
    for (const target of ["//evil.example/x?y=1", "/%5Cevil.example/x", "///evil.example"]) {
      const res = await fetch(`${site.url}${target}`, { redirect: "manual" });
      const location = res.headers.get("location");
      if (location !== null) expect(location).toMatch(/^\/(?![/\\])/);
      expect([200, 301, 404]).toContain(res.status);
    }
    const app = createApp(loadConfig({ SESSION_SECRET: SECRET, DIST_DIR: dist }, ROOT));
    const collapsed = await app.fetch(new Request("https://app.halterio.com//evil.example/x?y=1"));
    expect(collapsed.status).toBe(301);
    expect(collapsed.headers.get("location")).toBe("/evil.example/x?y=1");
  });

  test("/healthz", async () => {
    const res = await fetch(`${site.url}/healthz`);
    expect(res.status).toBe(200);
    expect(await res.text()).toBe("ok");
    expect(res.headers.get("cache-control")).toBe("no-store");
  });
});

describe("dev mode", () => {
  test("DEV_BEARER signs in at once; the token is user@org and nothing is refreshed", async () => {
    await setState({ devAuth: true });
    const devSite = startApp({ AUTH_MODE: "dev", DEV_BEARER: "rig-user@rig-org", SESSION_SECRET: "" });
    try {
      const b = new Browser(devSite.url);
      expect(await b.session()).toEqual({ signedIn: false, signInAvailable: true });
      const start = await b.go("/auth/sign-in?next=/s/abc");
      expect(start.status).toBe(303);
      expect(start.headers.get("location")).toBe("/s/abc");
      expect(await b.session()).toEqual({
        signedIn: true,
        user: { id: "rig-user", email: "rig-user@dev.local" },
        org: { id: "rig-org", name: "Dev" },
        edgeHttp: edge.url,
        edgeWs: edge.url.replace("http", "ws"),
        authMode: "dev",
      });
      const token = await b.token();
      expect(token.status).toBe(200);
      expect(token.body.accessToken).toBe("rig-user@rig-org");
      expect(token.body.expiresAt - Date.now()).toBeGreaterThan(3_500_000);
      expect(token.body.org).toEqual({ id: "rig-org", name: "Dev" });

      // The proxy sends the dev bearer.
      expect((await b.api("/api/edge/cloud/rig-org/computers")).status).toBe(200);
      expect((await edgeCalls()).at(-1)!.auth).toBe("Bearer rig-user@rig-org");
      expect((await b.api("/api/edge/cloud/other-org/computers")).status).toBe(403);

      // Switching the workspace rewrites the bearer; creating one is refused.
      expect((await b.post("/api/workspace", { organizationId: "org-two" })).status).toBe(200);
      expect((await b.token()).body.accessToken).toBe("rig-user@org-two");
      expect((await b.post("/api/workspace", { name: "New" })).status).toBe(400);

      expect((await edgeLog()).refreshCalls).toBe(0);
      expect((await edgeCalls()).some((c) => c.path.startsWith("/auth/"))).toBe(false);
    } finally {
      devSite.stop();
    }
  });

  test("without DEV_BEARER a form asks who to be", async () => {
    const devSite = startApp({ AUTH_MODE: "dev", SESSION_SECRET: "" });
    try {
      const b = new Browser(devSite.url);
      const page = await b.go("/auth/sign-in?next=/computers");
      expect(page.status).toBe(200);
      const html = await page.text();
      expect(html).toContain('action="/auth/dev"');
      expect(html).toContain('name="next" value="/computers"');
      expect(html).not.toContain("<script");
      expect(html).not.toContain("<style");
      expect(page.headers.get("content-security-policy")).toContain("form-action 'self'");

      const form = (fields: Record<string, string>, origin: string | null = devSite.url) =>
        b.go("/auth/dev", { method: "POST", body: new URLSearchParams(fields).toString(), headers: { "content-type": "application/x-www-form-urlencoded", ...(origin ? { origin } : {}) } });
      expect((await form({ user: "ada", org: "acme", next: "/computers" }, "https://evil.example")).status).toBe(403);
      expect((await form({ user: "a@b", org: "acme", next: "/" })).status).toBe(400);
      expect(b.jar.has("halterio_app")).toBe(false);
      const done = await form({ user: "ada", org: "acme", next: "/computers" });
      expect(done.status).toBe(303);
      expect(done.headers.get("location")).toBe("/computers");
      expect((await b.token()).body.accessToken).toBe("ada@acme");
      expect((await form({ user: "ada", org: "acme", next: "//evil.example" })).headers.get("location")).toBe("/");
    } finally {
      devSite.stop();
    }
  });

  const run = async (env: Record<string, string>) => {
    const proc = Bun.spawn(["bun", "server/main.ts"], { cwd: ROOT, env: { PATH: process.env.PATH ?? "", PORT: "0", DIST_DIR: dist, ...env }, stdout: "pipe", stderr: "pipe" });
    const timer = setTimeout(() => proc.kill(), 4000);
    const code = await proc.exited;
    clearTimeout(timer);
    return { code, stderr: await new Response(proc.stderr).text() };
  };

  test("refuses to start in dev mode on a public origin", async () => {
    const res = await run({ AUTH_MODE: "dev", SITE_URL: "https://app.halterio.com" });
    expect(res.code).toBe(1);
    expect(res.stderr).toContain("AUTH_MODE=dev is only for a localhost SITE_URL");
    expect((await run({ AUTH_MODE: "dev", SITE_URL: "http://localhost.evil.example" })).code).toBe(1);
    expect((await run({ AUTH_MODE: "dev", DEV_BEARER: "nobody" })).code).toBe(1);
    expect((await run({ SITE_URL: "http://app.halterio.com", SESSION_SECRET: SECRET })).code).toBe(1);
  });

  test("a production server refuses a SESSION_SECRET under 32 bytes (W-05)", () => {
    const short = "x".repeat(31);
    const long = "x".repeat(32);
    expect(() => loadConfig({ NODE_ENV: "production", SESSION_SECRET: short }, ROOT)).toThrow("SESSION_SECRET must be at least 32 bytes");
    expect(() => loadConfig({ RAILWAY_ENVIRONMENT: "production", SESSION_SECRET: short }, ROOT)).toThrow("at least 32 bytes");
    expect(loadConfig({ NODE_ENV: "production", SESSION_SECRET: long }, ROOT).secret).toBe(long);
    // Unset still means sign-in is off, and local runs take a short one.
    expect(loadConfig({ NODE_ENV: "production" }, ROOT).secret).toBeUndefined();
    expect(loadConfig({ SESSION_SECRET: short }, ROOT).secret).toBe(short);
  });

  test("main.ts starts, serves and stops on SIGTERM", async () => {
    const port = 20000 + Math.floor(Math.random() * 20000);
    const proc = Bun.spawn(["bun", "server/main.ts"], {
      cwd: ROOT,
      env: { PATH: process.env.PATH ?? "", PORT: String(port), DIST_DIR: dist, AUTH_MODE: "dev", DEV_BEARER: "rig-user@rig-org", SITE_URL: `http://localhost:${port}`, EDGE_URL: edge.url },
      stdout: "pipe",
      stderr: "pipe",
    });
    try {
      let up = false;
      for (let i = 0; i < 100 && !up; i++) {
        try {
          up = (await fetch(`http://localhost:${port}/healthz`)).ok;
        } catch {
          await Bun.sleep(50);
        }
      }
      expect(up).toBe(true);
      expect((await fetch(`http://localhost:${port}/s/abc`)).status).toBe(200);
    } finally {
      proc.kill("SIGTERM");
    }
    // On Windows Bun terminates the child directly (128 + SIGTERM). On
    // POSIX the server's handler must run and exit cleanly.
    expect(await proc.exited).toBe(process.platform === "win32" ? 143 : 0);
    expect(await new Response(proc.stderr).text()).toContain("AUTH_MODE=dev: sign-in is OFF");
    // Dev mode listens on loopback only.
    expect(await new Response(proc.stdout).text()).toContain(`halterio app on 127.0.0.1:${port}`);
  });
});
