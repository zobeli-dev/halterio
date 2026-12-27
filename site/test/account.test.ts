// Sign-in and the workspace through the site's own server, against a fake edge and AuthKit.
//   cd site && bun test

import { afterAll, beforeAll, beforeEach, describe, expect, test } from "bun:test";
import path from "node:path";
import { seal, unseal } from "../account";
import { startFakeEdge } from "./fake-edge";

const edge = startFakeEdge();
const PORT = 20000 + Math.floor(Math.random() * 20000);
const SITE = `http://localhost:${PORT}`;
let site: ReturnType<typeof Bun.spawn>;

beforeAll(async () => {
  site = Bun.spawn(["bun", "server.ts"], {
    cwd: path.resolve(import.meta.dir, ".."),
    env: { ...process.env, PORT: String(PORT), NODE_ENV: "development", SESSION_SECRET: "test-secret-0123456789", ACCOUNT_EDGE: edge.url, WORKOS_API_BASE: edge.url, WORKOS_CLIENT_ID: "client_test", SITE_URL: SITE },
    stdout: "ignore",
    stderr: "ignore",
  });
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(`${SITE}/healthz`)).ok) return;
    } catch {}
    await Bun.sleep(50);
  }
  throw new Error("the site didn't start");
});

afterAll(() => {
  site.kill();
  edge.server.stop(true);
});

const setState = (s: Record<string, unknown>) => fetch(`${edge.url}/__state`, { method: "POST", body: JSON.stringify(s) });
const edgeCalls = async () => ((await (await fetch(`${edge.url}/__calls`)).json()) as { calls: { method: string; path: string; body?: Record<string, unknown> }[] }).calls;

beforeEach(async () => {
  await setState({ orgs: [{ organizationId: "org_one", name: "Personal" }], tokenTtlS: 300 });
});

/** A browser: cookies, no automatic redirects. */
class Browser {
  jar = new Map<string, string>();
  async go(url: string, init: RequestInit = {}): Promise<Response> {
    const headers = new Headers(init.headers);
    if (this.jar.size) headers.set("cookie", [...this.jar].map(([k, v]) => `${k}=${v}`).join("; "));
    const res = await fetch(url.startsWith("http") ? url : `${SITE}${url}`, { ...init, headers, redirect: "manual" });
    for (const c of res.headers.getSetCookie()) {
      const [pair, ...attrs] = c.split(";");
      const [name, value] = [pair!.slice(0, pair!.indexOf("=")), pair!.slice(pair!.indexOf("=") + 1)];
      if (attrs.some((a) => a.trim() === "Max-Age=0")) this.jar.delete(name);
      else this.jar.set(name, value);
    }
    return res;
  }
  post(url: string, body: unknown, origin: string | null = SITE) {
    return this.go(url, { method: "POST", body: JSON.stringify(body), headers: { "content-type": "application/json", ...(origin ? { origin } : {}) } });
  }
  async account() {
    return (await (await this.go("/api/account")).json()) as Record<string, any>;
  }
  /** Sign in through AuthKit; answers where the site sent the browser. */
  async signIn(next = "/account") {
    const start = await this.go(`/auth/sign-in?next=${encodeURIComponent(next)}`);
    expect(start.status).toBe(302);
    const authorize = new URL(start.headers.get("location")!);
    expect(authorize.origin).toBe(edge.url);
    expect(authorize.searchParams.get("redirect_uri")).toBe(`${SITE}/auth/callback`);
    expect(authorize.searchParams.get("client_id")).toBe("client_test");
    const back = await fetch(authorize, { redirect: "manual" });
    const callback = await this.go(back.headers.get("location")!);
    return { status: callback.status, location: callback.headers.get("location") };
  }
}

describe("account", () => {
  test("signed out", async () => {
    expect(await new Browser().account()).toEqual({ signedIn: false, signInAvailable: true });
  });

  test("signs in, lands on the only workspace, and signs out", async () => {
    const b = new Browser();
    expect(await b.signIn("/account?from=app")).toEqual({ status: 303, location: "/account?from=app" });
    expect(b.jar.has("halterio_session")).toBe(true);
    expect(b.jar.get("halterio_account")).toBe("1");
    expect(b.jar.has("halterio_signin")).toBe(false);
    expect(await b.account()).toEqual({ signedIn: true, user: { id: "user_1", email: "ada@example.com", name: "Ada" }, org: { id: "org_one", name: "Personal" } });

    // Sign out clears both cookies.
    const out = await b.go("/auth/sign-out", { method: "POST", headers: { origin: SITE } });
    expect(out.status).toBe(303);
    expect(b.jar.size).toBe(0);
    expect((await b.account()).signedIn).toBe(false);
  });

  test("a sign-in finishes only in the browser that started it (PKCE)", async () => {
    const mine = new Browser();
    const start = await mine.go("/auth/sign-in");
    const authorize = new URL(start.headers.get("location")!);
    expect(authorize.searchParams.get("code_challenge_method")).toBe("S256");
    expect(authorize.searchParams.get("code_challenge")).toMatch(/^[\w-]{43}$/);
    const code = new URL((await fetch(authorize, { redirect: "manual" })).headers.get("location")!).searchParams.get("code");

    // The code is stolen: another browser puts it into a sign-in of its own.
    const theirs = new Browser();
    const state = new URL((await theirs.go("/auth/sign-in")).headers.get("location")!).searchParams.get("state");
    const stolen = await theirs.go(`/auth/callback?code=${code}&state=${state}`);
    expect(stolen.headers.get("location")).toBe("/account?error=signin");
    expect((await theirs.account()).signedIn).toBe(false);
  });

  test("a sign-in in an older tab doesn't end the newer one", async () => {
    const b = new Browser();
    const begin = async () => new URL((await b.go("/auth/sign-in")).headers.get("location")!);
    const finish = async (authorize: URL) => (await b.go((await fetch(authorize, { redirect: "manual" })).headers.get("location")!)).headers.get("location");
    const [older, newer] = [await begin(), await begin()];
    expect(await finish(older)).toBe("/account?error=expired");
    expect((await b.account()).signedIn).toBe(false);
    expect(await finish(newer)).toBe("/account");
    expect((await b.account()).signedIn).toBe(true);
  });

  test("only this site's pages may post", async () => {
    const b = new Browser();
    await b.signIn();
    expect((await b.post("/api/workspace", { organizationId: "org_one" }, "https://evil.example")).status).toBe(403);
    expect((await b.post("/api/workspace", { organizationId: "org_one" }, null)).status).toBe(403);
  });

  test("sells nothing: the purchase routes are gone", async () => {
    const b = new Browser();
    await b.signIn();
    for (const route of ["/api/checkout", "/api/portal"]) expect((await b.post(route, {})).status).toBe(404);
    expect((await edgeCalls()).filter((c) => c.path.startsWith("/cloud/"))).toEqual([]);
  });

  test("refreshes an expiring token and keeps the workspace", async () => {
    await setState({ tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    const before = b.jar.get("halterio_session");
    expect((await b.account()).signedIn).toBe(true);
    expect(b.jar.get("halterio_session")).not.toBe(before);
    expect((await b.account()).org.id).toBe("org_one");
    const refreshes = (await edgeCalls()).filter((c) => c.path === "/auth/refresh").slice(-2);
    for (const r of refreshes) expect(r.body!.organizationId).toBe("org_one");
  });

  test("a revoked session signs out", async () => {
    await setState({ tokenTtlS: 30 });
    const b = new Browser();
    await b.signIn();
    await setState({ revoke: true });
    expect(await b.account()).toEqual({ signedIn: false, signInAvailable: true, expired: true });
    expect(b.jar.size).toBe(0);
  });

  test("no workspace yet: name one", async () => {
    await setState({ orgs: [] });
    const b = new Browser();
    await b.signIn();
    expect(await b.account()).toMatchObject({ signedIn: true, org: null, orgs: [] });
    expect((await b.post("/api/workspace", { name: "  " })).status).toBe(400);
    const created = await b.post("/api/workspace", { name: "Ada's" });
    expect(created.status).toBe(200);
    expect((await b.account()).org).toMatchObject({ name: "Ada's" });
  });

  test("several workspaces: pick one of them only", async () => {
    await setState({ orgs: [{ organizationId: "org_a", name: "A" }, { organizationId: "org_b", name: "B" }] });
    const b = new Browser();
    await b.signIn();
    expect((await b.account()).orgs).toEqual([{ id: "org_a", name: "A" }, { id: "org_b", name: "B" }]);
    expect((await b.post("/api/workspace", { organizationId: "org_zzz" })).status).toBe(403);
    expect((await b.post("/api/workspace", { organizationId: "org_b" })).status).toBe(200);
    expect((await b.account()).org).toEqual({ id: "org_b", name: "B" });
  });

  test("the callback checks its state, and next stays on this site", async () => {
    const b = new Browser();
    const forged = await b.go("/auth/callback?code=code_ok&state=forged");
    expect(forged.headers.get("location")).toBe("/account?error=expired");
    const start = await b.go(`/auth/sign-in?next=${encodeURIComponent("https://evil.example/")}`);
    const pending = await unseal<{ next: string }>("test-secret-0123456789", "pending", b.jar.get("halterio_signin"));
    expect(pending?.next).toBe("/account");
    expect(start.status).toBe(302);
    // A cookie sealed with another secret, or edited, reads as signed out.
    b.jar.set("halterio_session", await seal("other-secret", "session", { user: { id: "x" } }));
    expect((await b.account()).signedIn).toBe(false);
  });
});
