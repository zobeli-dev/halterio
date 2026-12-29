// The proxy's allowlist and the sign-in return path, table-driven.

import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, test } from "bun:test";
import { ROUTES, edgeSegments, isSignInUrl, matchEdgeRoute } from "../allowlist";
import { loadConfig } from "../config";
import { isScreenHost } from "../screen-hosts";
import { safeNext } from "../session";

const ORG = "org_01ABC";
const CC = "cc-3f6c1f0e-9d2b-4c8a-8f55-0123456789ab";
const SB = "sb-5b0f3a2c-9d2b-4c8a-8f55-0123456789ab";

describe("matchEdgeRoute", () => {
  const allow: [string, string][] = [
    ["GET", `/cloud/${ORG}`],
    ["DELETE", `/cloud/${ORG}`],
    ["POST", `/cloud/${ORG}/enable`],
    ["GET", `/cloud/${ORG}/models`],
    ["GET", `/cloud/${ORG}/providers`],
    ["PUT", `/cloud/${ORG}/providers/boat`],
    ["DELETE", `/cloud/${ORG}/providers/sprites`],
    ["POST", `/cloud/${ORG}/providers/railway/connect`],
    ["GET", `/cloud/${ORG}/providers/flows/flow-1`],
    ["POST", `/cloud/${ORG}/providers/default`],
    ["PUT", `/cloud/${ORG}/use`],
    ["GET", `/cloud/${ORG}/sessions`],
    ["POST", `/cloud/${ORG}/sessions`],
    ["DELETE", `/cloud/${ORG}/sessions/chat-1`],
    ["POST", `/cloud/${ORG}/sessions/chat-1/wake`],
    ["POST", `/cloud/${ORG}/sessions/chat-1/sleep`],
    ["POST", `/cloud/${ORG}/sessions/chat-1/retry`],
    ["GET", `/cloud/${ORG}/computers`],
    ["POST", `/cloud/${ORG}/computers`],
    ["DELETE", `/cloud/${ORG}/computers/${CC}`],
    ["POST", `/cloud/${ORG}/computers/${CC}/pair`],
    ["POST", `/cloud/${ORG}/computers/${CC}/start`],
    ["POST", `/cloud/${ORG}/computers/${CC}/stop`],
    ["POST", `/cloud/${ORG}/computers/${CC}/update`],
    ["POST", `/cloud/${ORG}/computers/${CC}/screen`],
    ["POST", `/cloud/${ORG}/computers/${CC}/open`],
    ["GET", `/cloud/${ORG}/sandboxes`],
    ["DELETE", `/cloud/${ORG}/sandboxes/${SB}`],
    ["POST", `/cloud/${ORG}/sandboxes/${SB}/start`],
    ["POST", `/cloud/${ORG}/sandboxes/${SB}/stop`],
    ["GET", `/vault/${ORG}`],
    ["PUT", `/vault/${ORG}/credentials/github`],
    ["PATCH", `/vault/${ORG}/credentials/anthropic-key`],
    ["DELETE", `/vault/${ORG}/credentials/openai-key`],
    ["GET", `/vault/${ORG}/accounts/github`],
    ["POST", `/vault/${ORG}/accounts/github/active`],
    ["DELETE", `/vault/${ORG}/accounts/github/slot-1`],
    ["POST", `/vault/${ORG}/devices/dev-1/revoke`],
    ["POST", `/vault/${ORG}/disable`],
    ["GET", `/vault/${ORG}/github/repos`],
    ["GET", `/vault/${ORG}/github/branches`],
    ["POST", `/vault/${ORG}/github/device`],
    ["POST", `/vault/${ORG}/github/device/flow-1`],
    ["GET", "/device/69406f9f-3bde-4276-afc0-8f1572252bcb/status"],
    ["POST", "/device/cloud-abc/nudge"],
    ["GET", "/chat2/926d748d-0000-4000-8000-000000000000/tail"],
    ["GET", "/account/devices"],
    ["POST", "/account/devices"],
    ["POST", "/account/devices/browser-0123456789abcdef/revoke"],
    ["POST", "/account/devices/phone-0123456789abcdef/approve"],
    ["POST", "/account/lock"],
    ["POST", "/ticket"],
    ["GET", "/bot/settings"],
    ["PUT", "/bot/settings"],
    ["GET", "/bot/tasks"],
    ["GET", "/bot/linear/install"],
    ["POST", "/bot/links/github"],
    ["DELETE", "/bot/links/linear"],
    ["DELETE", "/bot/links/github"],
  ];

  test.each(allow)("allows %s %s", (method, path) => {
    expect(matchEdgeRoute(method, path, ORG)).toMatchObject({ kind: "allow", path });
  });

  test("every listed route is covered above", () => {
    const covered = new Set(allow.map(([method, path]) => `${method} ${path.split("/").length}`));
    expect(covered.size).toBeGreaterThan(0);
    expect(allow.length).toBe(ROUTES.reduce((n, r) => n + r.methods.length, 0));
  });

  const forbidden: [string, string][] = [
    ["GET", "/cloud/org_other"],
    ["GET", "/cloud/org_other/computers"],
    ["POST", `/cloud/org_other/computers/${CC}/pair`],
    ["POST", `/cloud/org_other/computers/${CC}/screen`],
    ["GET", "/cloud/org_other/sandboxes"],
    ["DELETE", `/cloud/org_other/sandboxes/${SB}`],
    ["POST", `/cloud/org_other/sandboxes/${SB}/stop`],
    ["GET", "/cloud/org_other/providers"],
    ["PUT", "/cloud/org_other/providers/boat"],
    ["GET", "/vault/org_other"],
    ["PUT", "/vault/org_other/credentials/github"],
    ["GET", `/cloud/${ORG.toLowerCase()}`],
    ["GET", `/cloud/${ORG}x`],
    // Another workspace wins over a wrong method: nothing is learned about it.
    ["PUT", "/cloud/org_other/computers"],
  ];
  test.each(forbidden)("refuses another workspace: %s %s", (method, path) => {
    expect(matchEdgeRoute(method, path, ORG)).toEqual({ kind: "forbidden" });
  });

  const wrongMethod: [string, string][] = [
    ["DELETE", "/device/x/status"],
    ["POST", "/device/x/status"],
    ["GET", "/device/x/nudge"],
    ["PUT", `/cloud/${ORG}/computers`],
    ["GET", `/cloud/${ORG}/enable`],
    ["POST", `/cloud/${ORG}`],
    ["POST", "/chat2/c1/tail"],
    ["GET", `/vault/${ORG}/credentials/github`],
    ["HEAD", `/cloud/${ORG}`],
    ["GET", `/cloud/${ORG}/computers/${CC}/screen`],
    ["GET", `/cloud/${ORG}/computers/${CC}/open`],
    // The browser lists, starts, stops and deletes; it never makes one.
    ["POST", `/cloud/${ORG}/sandboxes`],
    ["GET", `/cloud/${ORG}/sandboxes/${SB}/start`],
    ["POST", `/cloud/${ORG}/sandboxes/${SB}`],
    ["GET", `/cloud/${ORG}/providers/boat`],
    ["POST", `/cloud/${ORG}/providers/boat`],
    ["GET", `/cloud/${ORG}/providers/boat/connect`],
    ["DELETE", `/cloud/${ORG}/providers/default`],
  ];
  test.each(wrongMethod)("wrong method: %s %s", (method, path) => {
    expect(matchEdgeRoute(method, path, ORG)).toEqual({ kind: "method" });
  });

  const notFound: [string, string][] = [
    ["POST", "/auth/refresh"],
    ["POST", "/auth/exchange"],
    ["GET", "/auth/orgs"],
    ["GET", `/registry/${ORG}/rows`],
    ["POST", `/registry/${ORG}/push`],
    ["POST", `/registry/${ORG}/reset`],
    ["GET", `/registry/${ORG}/ws`],
    ["GET", "/admin/x"],
    ["GET", "/dev/x"],
    ["GET", "/runner/x"],
    ["GET", "/workspace/x"],
    ["GET", "/session/x"],
    ["GET", "/blob/x/y"],
    ["GET", "/chat2/c1/rows"],
    ["GET", "/chat2/c1/diff"],
    ["POST", "/chat2/c1/reset"],
    ["POST", "/chat2/c1/checkpoint"],
    ["GET", "/device/d1/ws"],
    ["GET", "/device/d1/sidecar/x"],
    ["POST", `/vault/${ORG}/grant`],
    ["POST", `/vault/${ORG}/devices/enroll`],
    ["PUT", `/vault/${ORG}/credentials/stripe`],
    ["DELETE", `/cloud/${ORG}/computers/not-a-cc`],
    ["POST", `/cloud/${ORG}/computers/cc-short/pair`],
    ["POST", `/cloud/${ORG}/computers/cc-short/screen`],
    ["POST", `/cloud/${ORG}/computers/${CC}/screen/desktop`],
    ["POST", `/cloud/${ORG}/computers/${CC}/screens`],
    ["GET", `/cloud/${ORG}/computers/${CC}/pair/extra`],
    // Only the host engine pairs, resizes, reports activity and publishes ports.
    ["POST", `/cloud/${ORG}/sandboxes/${SB}/pair`],
    ["POST", `/cloud/${ORG}/sandboxes/${SB}/resize`],
    ["POST", `/cloud/${ORG}/sandboxes/${SB}/activity`],
    ["POST", `/cloud/${ORG}/sandboxes/${SB}/port`],
    ["POST", `/cloud/${ORG}/sandboxes/${SB}/screen`],
    // Only `sb-<uuid>` ids: not a computer's, not a short or upper-case one, not a path.
    ["DELETE", `/cloud/${ORG}/sandboxes/${CC}`],
    ["DELETE", `/cloud/${ORG}/sandboxes/sb-short`],
    ["POST", `/cloud/${ORG}/sandboxes/${SB.toUpperCase()}/stop`],
    ["POST", `/cloud/${ORG}/sandboxes/${SB}x/start`],
    ["POST", `/cloud/${ORG}/sandboxes/${SB}/start/now`],
    // Halterio sells nothing: no usage or billing, and no page that pretends to be a provider.
    ["GET", `/cloud/${ORG}/usage`],
    ["GET", `/cloud/${ORG}/billing`],
    ["POST", `/cloud/${ORG}/billing/checkout`],
    ["PUT", `/cloud/${ORG}/providers/Boat`],
    ["PUT", `/cloud/${ORG}/providers/flows`],
    ["POST", `/cloud/${ORG}/providers/default/connect`],
    ["GET", `/cloud/${ORG}/providers/oauth/boat/callback`],
    ["GET", "/cloud/oauth/boat/callback"],
    ["GET", "/cloud"],
    ["GET", "/"],
    ["GET", ""],
    ["GET", "cloud/x"],
    ["GET", `/cloud/${ORG}/`],
    ["GET", `//cloud/${ORG}`],
    ["GET", `/cloud//${ORG}`],
    ["GET", `/cloud/${ORG}/../${ORG}`],
    ["GET", `/cloud/${ORG}/./computers`],
    ["GET", `/cloud/${ORG}/%2e%2e/${ORG}`],
    ["GET", `/cloud/${ORG}%2fcomputers`],
    ["GET", `/cloud/${ORG}%2Fcomputers`],
    ["GET", `/cloud/${ORG}%5ccomputers`],
    ["GET", `/cloud/${ORG}\\computers`],
    ["GET", `/cloud/${ORG}/computers%00`],
    ["GET", `/cloud/${ORG}/computers\0`],
    ["GET", `/cloud/${ORG}/%zz`],
    ["GET", `/cloud/${ORG}/comp%75ters%`],
    ["GET", `/device/${"x".repeat(129)}/status`],
    ["GET", "/device/a b/status"],
    ["GET", "/device/a%20b/status"],
    ["GET", `/${"a/".repeat(600)}`],
  ];
  test.each(notFound)("not found: %s %j", (method, path) => {
    expect(matchEdgeRoute(method, path, ORG)).toEqual({ kind: "notFound" });
  });

  test("the forwarded path is rebuilt from the matched segments", () => {
    // A percent-encoded letter decodes to the same route; the edge gets the plain form.
    expect(matchEdgeRoute("GET", `/cloud/${ORG}/comp%75ters`, ORG)).toMatchObject({ kind: "allow", path: `/cloud/${ORG}/computers` });
    expect(matchEdgeRoute("DELETE", `/cloud/${ORG}/providers/boat`, ORG)).toMatchObject({ query: ["forget"], signIn: false });
    expect(matchEdgeRoute("POST", `/cloud/${ORG}/providers/boat/connect`, ORG)).toMatchObject({ query: [], signIn: true });
  });

  test("edgeSegments", () => {
    expect(edgeSegments("/a/b")).toEqual(["a", "b"]);
    expect(edgeSegments("/a//b")).toBeUndefined();
    expect(edgeSegments("/a/..")).toBeUndefined();
    expect(edgeSegments("a")).toBeUndefined();
  });
});

describe("isSignInUrl", () => {
  test.each([
    ["https://boat.dev/oauth/authorize?client_id=x&state=y", true],
    ["https://backboard.railway.com/oauth/auth", true],
    ["http://boat.dev/oauth/authorize", false],
    ["https://boat.dev@evil.example/", false],
    ["javascript:alert(1)", false],
    ["data:text/html,x", false],
    ["/computers", false],
    ["", false],
    [undefined, false],
    [42, false],
  ] as [unknown, boolean][])("%j → %j", (value, ok) => {
    expect(isSignInUrl(value, "https://api.halterio.com")).toBe(ok);
    // An edge on this computer adds pages on this computer, nothing else.
    expect(isSignInUrl(value, "http://127.0.0.1:8787")).toBe(ok);
  });

  test("the local edge's fake provider has its page on this computer", () => {
    const page = "http://127.0.0.1:8787/dev/cloud/fake-oauth?state=s";
    expect(isSignInUrl(page, "http://localhost:8787")).toBe(true);
    expect(isSignInUrl(page, "https://api.halterio.com")).toBe(false);
    expect(isSignInUrl("http://user:pw@127.0.0.1:8787/", "http://localhost:8787")).toBe(false);
  });
});

describe("isScreenHost", () => {
  test.each([
    ["sb-1-desktop.on.boat.dev", true],
    ["on.boat.dev", false],
    ["boat.dev", false],
    ["on.boat.dev.evil.example", false],
    ["evil-on.boat.dev", false],
  ])("%s → %j", (host, ok) => {
    expect(isScreenHost(host)).toBe(ok);
  });
});

describe("safeNext", () => {
  test.each([
    ["/", "/"],
    ["/s/abc", "/s/abc"],
    ["/c/abc?x=1", "/c/abc?x=1"],
    ["/s/3f6c?demo=1&demoSpeed=0", "/s/3f6c?demo=1&demoSpeed=0"],
    ["/settings/appearance", "/settings/appearance"],
    ["/computers/cc-079ab70d/browser", "/computers/cc-079ab70d/browser"],
    ["/authors", "/authors"],
    ["//evil.example", "/"],
    ["/\\evil.example", "/"],
    ["https://evil.example", "/"],
    ["javascript:alert(1)", "/"],
    ["/auth/sign-out", "/"],
    ["/auth/callback?code=x", "/"],
    ["/api/token", "/"],
    ["/a b", "/"],
    ["/a\nb", "/"],
    ["/a#frag", "/"],
    ["/<script>", "/"],
    ["relative", "/"],
    ["", "/"],
    [null, "/"],
    [undefined, "/"],
    [`/${"x".repeat(512)}`, "/"],
  ] as [string | null | undefined, string][])("%j → %j", (value, expected) => {
    expect(safeNext(value)).toBe(expected);
  });
});

describe("loadConfig", () => {
  const root = resolve("/srv/app");
  const load = (env: Record<string, string>) => loadConfig(env, root);

  test("production defaults", () => {
    expect(load({})).toMatchObject({
      port: 3000,
      siteUrl: "https://app.halterio.com",
      edgeHttp: "https://api.halterio.com",
      edgeWs: "wss://api.halterio.com",
      clientId: "client_01M5VYEARPK8GTADHY01FMACQX",
      workosBase: "https://api.workos.com",
      secret: undefined,
      authMode: "workos",
      cloudReturn: false,
      distDir: join(root, "dist"),
      development: false,
    });
  });

  test("development defaults to localhost; dev mode is local and loopback-only", () => {
    expect(load({ NODE_ENV: "development", PORT: "3100" })).toMatchObject({ siteUrl: "http://localhost:3100", hostname: "127.0.0.1" });
    const dev = load({ AUTH_MODE: "dev", PORT: "5190", SITE_URL: "http://localhost:5190", EDGE_URL: "http://127.0.0.1:27740/", DEV_BEARER: "rig-user@rig-org" });
    expect(dev).toMatchObject({ siteUrl: "http://localhost:5190", hostname: "127.0.0.1", edgeHttp: "http://127.0.0.1:27740", edgeWs: "ws://127.0.0.1:27740", devBearer: { user: "rig-user", org: "rig-org" } });
    // A deployed server listens on every interface (or HOST); a proxied Vite keeps it local.
    expect(load({}).hostname).toBeUndefined();
    expect(load({ HOST: "::" }).hostname).toBe("::");
    expect(load({ VITE_DEV_SERVER: "http://127.0.0.1:5173" }).hostname).toBe("127.0.0.1");
    expect(dev.secret).toBeString();
    // DEV_BEARER means nothing outside dev mode.
    expect(load({ DEV_BEARER: "a@b" }).devBearer).toBeUndefined();
  });

  test.each([
    [{ AUTH_MODE: "dev", SITE_URL: "https://app.halterio.com" }],
    // Dev mode must be asked for in full, with a local edge, and never on a deployed server.
    [{ AUTH_MODE: "dev", EDGE_URL: "http://127.0.0.1:27740" }],
    [{ AUTH_MODE: "dev", SITE_URL: "http://localhost:5190" }],
    [{ AUTH_MODE: "dev", SITE_URL: "http://localhost:5190", EDGE_URL: "https://api.halterio.com" }],
    [{ AUTH_MODE: "dev", SITE_URL: "http://localhost:5190", EDGE_URL: "http://127.0.0.1:27740", NODE_ENV: "production" }],
    [{ AUTH_MODE: "dev", SITE_URL: "http://localhost:5190", EDGE_URL: "http://127.0.0.1:27740", RAILWAY_ENVIRONMENT: "production" }],
    [{ AUTH_MODE: "dev", SITE_URL: "http://localhost.evil.example" }],
    [{ AUTH_MODE: "dev", SITE_URL: "http://192.168.1.5:3000" }],
    [{ AUTH_MODE: "dev", DEV_BEARER: "a@b@c" }],
    [{ AUTH_MODE: "dev", DEV_BEARER: "a b@c" }],
    [{ AUTH_MODE: "open" }],
    [{ SITE_URL: "http://app.halterio.com" }],
    [{ SITE_URL: "https://app.halterio.com/app" }],
    [{ SITE_URL: "ftp://app.halterio.com" }],
    [{ EDGE_URL: "not a url" }],
    [{ PORT: "abc" }],
  ] as [Record<string, string>][])("refuses %j", (env) => {
    expect(() => load(env)).toThrow();
  });
});

// WB-2: every account route the page calls through /api/edge is let through. The page's
// own sources are scanned for the paths it builds, so a new call can't be missed.
describe("the page's account calls", () => {
  const sources = (dir: string): string[] =>
    readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) return entry.name === "test" ? [] : sources(path);
      return /\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) ? [path] : [];
    });
  const called = new Set<string>();
  for (const file of sources(join(import.meta.dir, "../../src"))) {
    for (const m of readFileSync(file, "utf8").matchAll(/["'`](\/(?:account|ticket)[^"'`\s]*)["'`]/g)) {
      called.add(m[1]!.replace(/\$\{[^}]*\}/g, "browser-0123456789abcdef"));
    }
  }

  test("the scan finds them", () => {
    expect([...called].sort()).toEqual([
      "/account/devices",
      "/account/devices/browser-0123456789abcdef/approve",
      "/account/devices/browser-0123456789abcdef/revoke",
      "/account/devices?device=browser-0123456789abcdef",
      "/account/lock",
    ]);
  });

  test.each([...called])("%s is allowed", (call) => {
    const { pathname, searchParams } = new URL(call, "http://edge");
    const match = matchEdgeRoute("POST", pathname, ORG);
    expect(match).toMatchObject({ kind: "allow" });
    if (match.kind === "allow") expect(match.query).toEqual(expect.arrayContaining([...searchParams.keys()]));
  });
});
