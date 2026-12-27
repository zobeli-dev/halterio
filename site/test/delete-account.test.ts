// Deleting the account through the site's own server, against a fake edge and AuthKit.
//   cd site && bun test

import { afterAll, beforeAll, beforeEach, expect, test } from "bun:test";
import path from "node:path";
import { seal } from "../account";
import { MACHINES, startFakeEdge } from "./fake-edge";

const edge = startFakeEdge();
const PORT = 20000 + Math.floor(Math.random() * 20000);
const SITE = `http://localhost:${PORT}`;
const SECRET = "test-secret-0123456789";
let site: ReturnType<typeof Bun.spawn>;

beforeAll(async () => {
  site = Bun.spawn(["bun", "server.ts"], {
    cwd: path.resolve(import.meta.dir, ".."),
    env: { ...process.env, PORT: String(PORT), NODE_ENV: "development", SESSION_SECRET: SECRET, ACCOUNT_EDGE: edge.url, WORKOS_API_BASE: edge.url, WORKOS_CLIENT_ID: "client_test", SITE_URL: SITE },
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
type Call = { method: string; path: string; body?: Record<string, unknown>; query: Record<string, string>; auth?: string };
const edgeCalls = async () => ((await (await fetch(`${edge.url}/__calls`)).json()) as { calls: Call[] }).calls;
const started = async () => (await edgeCalls()).filter((c) => c.method === "POST" && c.path === "/account/deletion");

beforeEach(async () => {
  await setState({ orgs: [{ organizationId: "org_one", name: "Personal" }], tokenTtlS: 300, signInAs: "user_1", deletion: "on", machines: MACHINES, deletionState: { state: "running" }, deleted: false });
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
  /** Through AuthKit; answers where it began and where the site sent the browser. */
  async signIn(query: string) {
    const authorize = new URL((await this.go(`/auth/sign-in?${query}`)).headers.get("location")!);
    const callback = await this.go((await fetch(authorize, { redirect: "manual" })).headers.get("location")!);
    return { authorize, location: callback.headers.get("location") };
  }
  async page() {
    return (await (await this.go("/api/delete-account")).json()) as Record<string, any>;
  }
  async remove(choice: unknown, origin: string | null = SITE) {
    const res = await this.go("/api/delete-account", { method: "POST", body: JSON.stringify(choice), headers: { "content-type": "application/json", ...(origin ? { origin } : {}) } });
    return { status: res.status, body: (await res.json()) as Record<string, any> };
  }
}

const ALL = { keep: ["cc-1"], delete: ["sb-1", "cloud-1"] };
const signedIn = async () => {
  const b = new Browser();
  expect((await b.signIn("next=/delete-account")).location).toBe("/delete-account");
  return b;
};

test("signs in, asks about each machine, signs in once more, and deletes", async () => {
  expect(await new Browser().page()).toEqual({ signedIn: false, signInAvailable: true });
  const b = await signedIn();
  expect(await b.page()).toEqual({ signedIn: true, user: { id: "user_1", email: "ada@example.com", name: "Ada" }, confirmed: false, open: true, machines: MACHINES });
  // Without the second sign-in the edge isn't even asked.
  const before = (await started()).length;
  expect(await b.remove(ALL)).toMatchObject({ status: 403, body: { error: "sign_in_again" } });
  expect(await started()).toHaveLength(before);

  const again = await b.signIn("for=delete");
  // Asks for the password or code, whatever session AuthKit has, and says whose.
  expect(again.authorize.searchParams.get("max_age")).toBe("0");
  expect(again.authorize.searchParams.get("login_hint")).toBe("ada@example.com");
  expect(again.location).toBe("/delete-account?step=confirm");
  // Its code is for the edge alone: it was not traded in, and the browser can't read it.
  expect(b.jar.has("halterio_signin")).toBe(false);
  expect(b.jar.get("halterio_delete")).toStartWith("v1.");
  expect((await b.page()).confirmed).toBe(true);

  const done = await b.remove(ALL);
  expect(done.status).toBe(200);
  const sent = (await started()).at(-1)!;
  expect(sent.body).toMatchObject({ confirm: "delete my account", ...ALL });
  expect(sent.body!.code).toStartWith("code_");
  // Signed out here too, and whoever has the id may ask how far it is.
  expect(b.jar.size).toBe(0);
  const status = async () => (await new Browser().go(`/api/delete-account/${done.body.id}`)).json();
  expect(await status()).toEqual({ state: "running" });
  const left = [{ name: "workbench", provider: "Boat", id: "sb-99" }];
  await setState({ deletionState: { state: "done", left } });
  expect(await status()).toEqual({ state: "done", left });
});

test("an ordinary sign-in doesn't ask for the password again", async () => {
  const { authorize } = await new Browser().signIn("next=/account");
  expect(authorize.searchParams.has("max_age")).toBe(false);
  expect(authorize.searchParams.has("login_hint")).toBe(false);
});

test("somebody else's sign-in deletes nothing", async () => {
  const b = await signedIn();
  await setState({ signInAs: "user_2" });
  await b.signIn("for=delete");
  const refused = await b.remove(ALL);
  expect(refused).toMatchObject({ status: 403, body: { error: "sign_in_again" } });
  expect(refused.body.message).toContain("ada@example.com");
  // It takes another one, and the person is still signed in.
  expect(await b.page()).toMatchObject({ signedIn: true, confirmed: false });
});

test("a machine made meanwhile is asked about, with the same sign-in", async () => {
  const b = await signedIn();
  await b.signIn("for=delete");
  const more = [...MACHINES, { ...MACHINES[0]!, id: "cc-2", name: "second" }];
  await setState({ machines: more });
  expect(await b.remove(ALL)).toMatchObject({ status: 409, body: { error: "machines", machines: more } });
  expect((await b.page()).confirmed).toBe(true);
  expect((await b.remove({ ...ALL, delete: [...ALL.delete, "cc-2"] })).status).toBe(200);
});

test("says so when it can't begin for a moment, and keeps the sign-in made for it", async () => {
  const b = await signedIn();
  await b.signIn("for=delete");
  for (const deletion of ["busy", "under_way"]) {
    await setState({ deletion });
    expect(await b.remove(ALL)).toEqual({ status: 409, body: { error: deletion, message: "Try again in a few minutes." } });
  }
  await setState({ deletion: "on" });
  expect((await b.remove(ALL)).status).toBe(200);
});

test("only this site's pages may ask for it, and with both lists", async () => {
  const b = await signedIn();
  await b.signIn("for=delete");
  const before = (await started()).length;
  expect((await b.remove(ALL, "https://evil.example")).status).toBe(403);
  expect((await b.remove(ALL, null)).status).toBe(403);
  for (const choice of [{}, { keep: [] }, [], { keep: "cc-1", delete: [] }]) expect((await b.remove(choice)).status).toBe(400);
  expect(await started()).toHaveLength(before);
  expect((await new Browser().remove(ALL)).status).toBe(401);
});

test("an old confirmation, or one from elsewhere, isn't one", async () => {
  const b = await signedIn();
  b.jar.set("halterio_delete", await seal(SECRET, "delete", { code: "c", verifier: "v", at: Date.now() - 10 * 60_000 }));
  expect((await b.page()).confirmed).toBe(false);
  b.jar.set("halterio_delete", await seal("other-secret", "delete", { code: "c", verifier: "v", at: Date.now() }));
  expect((await b.page()).confirmed).toBe(false);
  // A session isn't a confirmation either.
  b.jar.set("halterio_delete", b.jar.get("halterio_session")!);
  expect((await b.page()).confirmed).toBe(false);
});

test("says so where accounts can't be deleted yet, or can't be right now", async () => {
  const b = await signedIn();
  await setState({ deletion: "off" });
  expect(await b.page()).toEqual({ signedIn: true, user: { id: "user_1", email: "ada@example.com", name: "Ada" }, open: false });
  await setState({ deletion: "down" });
  expect((await b.go("/api/delete-account")).status).toBe(502);
  await b.signIn("for=delete");
  expect((await b.remove(ALL)).status).toBe(502);
  // Nothing was spent.
  await setState({ deletion: "on" });
  expect((await b.remove(ALL)).status).toBe(200);
});

test("a sign-in that fails comes back to the page it was for", async () => {
  const b = await signedIn();
  const authorize = new URL((await b.go("/auth/sign-in?for=delete")).headers.get("location")!);
  const denied = await b.go(`/auth/callback?error=access_denied&state=${authorize.searchParams.get("state")}`);
  expect(denied.headers.get("location")).toBe("/delete-account?error=denied");
  expect((await b.page()).confirmed).toBe(false);
});

test("a sign-in that has ended meanwhile is told so", async () => {
  await setState({ tokenTtlS: 30 });
  const b = await signedIn();
  await setState({ revoke: true });
  expect(await b.page()).toEqual({ signedIn: false, signInAvailable: true, expired: true });
  expect(b.jar.size).toBe(0);
});
