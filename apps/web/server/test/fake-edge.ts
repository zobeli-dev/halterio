// A stand-in for the edge and WorkOS AuthKit, for server.test.ts and for trying the app
// server by hand:
//   PORT=4100 bun server/test/fake-edge.ts
//   SESSION_SECRET=dev-secret-0123456789 EDGE_URL=http://localhost:4100 \
//     WORKOS_API_BASE=http://localhost:4100 NODE_ENV=development bun server/main.ts
// Adapted from site/test/fake-edge.ts.
//
//   GET  /user_management/authorize   signs the configured user straight in
//   POST /auth/exchange, /auth/refresh, /auth/sign-out, GET|POST /auth/orgs
//   GET  /cloud/{org}, GET|POST /cloud/{org}/computers, POST …/computers/{id}/pair|screen,
//        GET /cloud/{org}/providers, PUT|DELETE …/providers/{id}, POST …/providers/{id}/connect,
//        GET …/providers/flows/{id}, POST …/providers/default
//   GET  /vault/{org}, PUT /vault/{org}/credentials/{provider}
//   GET  /device/{id}/status, POST /device/{id}/nudge, GET /chat2/{id}/tail
//   GET  /stream/…                    a slow two-part body (never on the allowlist)
//   POST /__state                     see `State`
//   GET  /__calls                     what the server sent

interface Org {
  organizationId: string;
  name: string;
}

export interface Call {
  method: string;
  path: string;
  search: string;
  body?: unknown;
  auth?: string;
  headers: Record<string, string>;
}

export const startFakeEdge = (port = 0) => {
  let nextTail: Promise<void> | undefined;
  const holdNextTail = () => {
    let release!: () => void;
    nextTail = new Promise<void>((resolve) => { release = resolve; });
    return release;
  };
  const state = {
    orgs: [{ organizationId: "org_one", name: "Personal" }] as Org[],
    tokenTtlS: 300,
    /** Refresh tokens still good (each refresh rotates it). */
    live: new Set<string>(),
    seq: 0,
    /** The provider's page a sign-in answers with. */
    signInUrl: "https://boat.dev/oauth/authorize?state=s1",
    /** /auth/refresh waits this long, so parallel refreshes overlap. */
    refreshDelayMs: 0,
    /** /auth/refresh answers this status instead of working. */
    refreshStatus: 0,
    /** Accept the dev bearer `user@org`, as the edge does with AUTH_MODE=dev. */
    devAuth: false,
    /** /auth/refresh refuses this organization although /auth/orgs still lists it. */
    refuseOrg: "",
    /** An edge from before `POST /auth/sign-out`. */
    noSignOut: false,
    refreshCalls: 0,
    /** Refreshes refused because the token was spent or revoked. */
    refreshRejected: 0,
  };
  const calls: Call[] = [];

  const b64 = (v: unknown) => Buffer.from(JSON.stringify(v)).toString("base64url");
  const token = (org?: string) =>
    `${b64({ alg: "none" })}.${b64({ sub: "user_1", exp: Math.floor(Date.now() / 1000) + state.tokenTtlS, jti: ++state.seq, ...(org ? { org_id: org } : {}) })}.sig`;
  const authed = (req: Request): { sub: string; org_id?: string } | undefined => {
    const bearer = req.headers.get("authorization")?.slice(7) ?? "";
    if (state.devAuth && /^[\w-]+@[\w-]+$/.test(bearer)) {
      const [sub, org] = bearer.split("@");
      return { sub: sub!, org_id: org! };
    }
    try {
      const c = JSON.parse(Buffer.from(bearer.split(".")[1] ?? "", "base64url").toString()) as { sub?: string; org_id?: string; exp?: number };
      return c.sub && c.exp && c.exp * 1000 > Date.now() ? { sub: c.sub, org_id: c.org_id } : undefined;
    } catch {
      return undefined;
    }
  };
  const json = (v: unknown, status = 200, headers: Record<string, string> = {}) => Response.json(v, { status, headers });
  const refreshToken = () => {
    const rt = `rt_${++state.seq}`;
    state.live.add(rt);
    return rt;
  };

  const server = Bun.serve({
    port,
    async fetch(req) {
      const url = new URL(req.url);
      const text = req.method === "GET" || req.method === "HEAD" ? "" : await req.text();
      let body: unknown;
      try {
        body = text ? JSON.parse(text) : undefined;
      } catch {
        body = text;
      }
      if (!url.pathname.startsWith("/__")) {
        calls.push({ method: req.method, path: url.pathname, search: url.search, body, auth: req.headers.get("authorization") ?? undefined, headers: Object.fromEntries(req.headers) });
      }

      if (url.pathname === "/__calls") return json({ calls, refreshCalls: state.refreshCalls, refreshRejected: state.refreshRejected });
      if (url.pathname === "/__state") {
        const b = (body ?? {}) as Record<string, unknown>;
        if (Array.isArray(b.orgs)) state.orgs = b.orgs as Org[];
        if (typeof b.tokenTtlS === "number") state.tokenTtlS = b.tokenTtlS;
        if (typeof b.signInUrl === "string") state.signInUrl = b.signInUrl;
        if (typeof b.refreshDelayMs === "number") state.refreshDelayMs = b.refreshDelayMs;
        if (typeof b.refreshStatus === "number") state.refreshStatus = b.refreshStatus;
        if (typeof b.devAuth === "boolean") state.devAuth = b.devAuth;
        if (typeof b.refuseOrg === "string") state.refuseOrg = b.refuseOrg;
        if (typeof b.noSignOut === "boolean") state.noSignOut = b.noSignOut;
        if (b.revoke) state.live.clear();
        if (b.resetCalls) {
          calls.length = 0;
          state.refreshCalls = 0;
          state.refreshRejected = 0;
        }
        return json({ ok: true });
      }

      if (url.pathname === "/user_management/authorize") {
        const back = new URL(url.searchParams.get("redirect_uri")!);
        back.searchParams.set("code", "code_ok");
        back.searchParams.set("state", url.searchParams.get("state") ?? "");
        return Response.redirect(back.toString(), 302);
      }
      if (url.pathname === "/auth/exchange") {
        // As the edge: no code without its PKCE verifier.
        if (!/^[\w.~-]{43,128}$/.test((body as { codeVerifier?: string })?.codeVerifier ?? "")) return json({ error: "missing codeVerifier" }, 400);
        if ((body as { code?: string })?.code !== "code_ok") return json({ error: "invalid code" }, 401);
        return json({ user: { id: "user_1", email: "ada@example.com", firstName: "Ada", lastName: null }, accessToken: token(), refreshToken: refreshToken() });
      }
      if (url.pathname === "/auth/refresh") {
        state.refreshCalls++;
        if (state.refreshDelayMs) await Bun.sleep(state.refreshDelayMs);
        if (state.refreshStatus) return json({ error: "boom" }, state.refreshStatus);
        const { refreshToken: rt, organizationId } = (body ?? {}) as { refreshToken?: string; organizationId?: string };
        if (!rt || !state.live.has(rt)) {
          state.refreshRejected++;
          return json({ error: "invalid refresh token" }, 401);
        }
        // As WorkOS: a refusal for the organization leaves the refresh token alone.
        if (organizationId && (organizationId === state.refuseOrg || !state.orgs.some((o) => o.organizationId === organizationId))) return json({ error: "not a member" }, 401);
        state.live.delete(rt);
        return json({ accessToken: token(organizationId), refreshToken: refreshToken() });
      }
      if (url.pathname === "/auth/sign-out" && req.method === "POST" && !state.noSignOut) {
        const { refreshToken: rt } = (body ?? {}) as { refreshToken?: string };
        if (!rt || !state.live.delete(rt)) return json({ error: "invalid refresh token" }, 401);
        return json({ ok: true });
      }
      if (url.pathname === "/auth/orgs") {
        if (!authed(req)) return json({ error: "invalid or missing bearer token" }, 401);
        if (req.method === "GET") return json({ orgs: state.orgs.map((o) => ({ id: `om_${o.organizationId}`, ...o })) });
        const org = { organizationId: `org_${++state.seq}`, name: String((body as { name?: string }).name) };
        state.orgs.push(org);
        return json({ organizationId: org.organizationId });
      }

      const who = authed(req);
      const parts = url.pathname.split("/").filter(Boolean);
      const orgScoped = parts[0] === "cloud" || parts[0] === "vault";
      if (orgScoped || parts[0] === "device" || parts[0] === "chat2") {
        if (!who) return json({ error: "unauthenticated", message: "Bad token." }, 401);
        if (orgScoped && who.org_id !== parts[1]) return json({ error: "forbidden", message: "Wrong organization." }, 403);
      }
      const rest = parts.slice(2).join("/");

      if (parts[0] === "cloud") {
        if (rest === "" && req.method === "GET") return json({ state: "on", awakeSessions: 0, maxAwakeSessions: 2, available: true });
        if (rest === "computers" && req.method === "GET") {
          return json({ computers: [{ id: "cc-00000000-0000-4000-8000-000000000001", state: "ready" }], limit: 1 }, 200, { "set-cookie": "edge=1", "access-control-allow-origin": "*" });
        }
        if (rest === "computers" && req.method === "POST") return json({ id: "cc-00000000-0000-4000-8000-000000000002", state: "creating" }, 201);
        if (/^computers\/cc-[0-9a-f-]{36}\/pair$/.test(rest) && req.method === "POST") return json({ link: "halterio://pair?secret=s3cret", address: "cc.on.boat.dev:443", name: "Halterio" });
        if (/^computers\/cc-[0-9a-f-]{36}$/.test(rest) && req.method === "DELETE") return new Response(null, { status: 204 });
        if (/^computers\/cc-[0-9a-f-]{36}\/screen$/.test(rest) && req.method === "POST") {
          const view = (body as { view?: unknown })?.view;
          if (view !== "desktop" && view !== "browser") return json({ error: "bad_request", message: "view must be one of desktop, browser." }, 400);
          if (view === "browser") return json({ view, pending: true });
          return json({ view, url: "https://sb-1-desktop.on.boat.dev/stream.html?theme=dark&overlay=0#token=s3cret", expiresAt: 1_900_000_000_000 });
        }
        if (rest === "providers" && req.method === "GET") return json({ providers: [], connections: [], defaults: {} });
        if (rest === "providers/default" && req.method === "POST") return json({ providers: [], connections: [], defaults: {} });
        if (rest.startsWith("providers/flows/")) return json({ state: "pending" });
        if (/^providers\/[a-z-]+\/connect$/.test(rest)) return json({ flowId: "flow-1", url: state.signInUrl, intervalSecs: 2, expiresAt: 1_900_000_000_000 });
        if (/^providers\/[a-z-]+$/.test(rest) && req.method === "PUT") {
          return (body as { key?: unknown })?.key === "bad" ? json({ error: "key_rejected", message: "Boat doesn’t know that key." }, 400) : json({ providers: [], connections: [], defaults: {} });
        }
        if (/^providers\/[a-z-]+$/.test(rest) && req.method === "DELETE") {
          return url.searchParams.get("forget") === "1" ? json({ providers: [], connections: [], defaults: {} }) : json({ error: "machines_left", message: "Boat still has machines.", computers: 1, sandboxes: 0 }, 409);
        }
      }
      if (parts[0] === "vault") {
        if (rest === "" && req.method === "GET") return json({ enabled: true, credentials: [] });
        if (/^credentials\/[\w-]+$/.test(rest) && req.method === "PUT") return json({ ok: true });
      }
      if (parts[0] === "device" && rest === "status" && req.method === "GET") return json({ hostConnected: true, hostSockets: 1 });
      if (parts[0] === "device" && rest === "nudge" && req.method === "POST") {
        const chatId = (body as { chatId?: unknown })?.chatId;
        return typeof chatId === "string" ? json({ delivered: true, queued: true }) : json({ error: "bad_chat_id" }, 400);
      }
      if (parts[0] === "chat2" && rest === "tail") {
        if (parts[1] === "none") return json({ error: "not_found" }, 404);
        // A test can hold the second part until it has read the first.
        const delay = nextTail;
        nextTail = undefined;
        const enc = new TextEncoder();
        const stream = new ReadableStream<Uint8Array>({
          async start(controller) {
            controller.enqueue(enc.encode('{"tail":['));
            await (delay ?? Bun.sleep(400));
            controller.enqueue(enc.encode('"late"]}'));
            controller.close();
          },
        });
        return new Response(stream, { headers: { "content-type": "application/json; charset=utf-8" } });
      }
      return json({ error: "not_found" }, 404);
    },
  });
  return { server, holdNextTail, url: `http://localhost:${server.port}` };
};

if (import.meta.main) {
  const { url } = startFakeEdge(Number(process.env.PORT ?? 4100));
  console.log(`fake edge and AuthKit on ${url}`);
}
