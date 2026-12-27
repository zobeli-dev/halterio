// A stand-in for the edge and WorkOS AuthKit, for account.test.ts and for trying the
// account page by hand (bun test/fake-edge.ts, then run the site with
// ACCOUNT_EDGE=http://localhost:4100 WORKOS_API_BASE=http://localhost:4100).
//
//   GET  /user_management/authorize   signs the configured user straight in
//   POST /auth/exchange               needs the code's PKCE verifier, as the real edge does
//   POST /auth/refresh, GET|POST /auth/orgs
//   POST /__state                     {orgs?, tokenTtlS?, revoke?}
//   GET  /__calls                     what the site sent

interface Org {
  organizationId: string;
  name: string;
}

export const startFakeEdge = (port = 0) => {
  const state = {
    orgs: [{ organizationId: "org_one", name: "Personal" }] as Org[],
    tokenTtlS: 300,
    /** Refresh tokens still good (each refresh rotates it). */
    live: new Set<string>(),
    /** The `code_challenge` each code was asked for with. A code works once. */
    codes: new Map<string, string>(),
    seq: 0,
  };
  const calls: { method: string; path: string; body?: unknown; auth?: string }[] = [];

  const b64 = (v: unknown) => Buffer.from(JSON.stringify(v)).toString("base64url");
  const token = (org?: string) =>
    `${b64({ alg: "none" })}.${b64({ sub: "user_1", exp: Math.floor(Date.now() / 1000) + state.tokenTtlS, ...(org ? { org_id: org } : {}) })}.sig`;
  const claims = (req: Request): { sub?: string; org_id?: string; exp?: number } => {
    const bearer = req.headers.get("authorization")?.slice(7) ?? "";
    try {
      return JSON.parse(Buffer.from(bearer.split(".")[1] ?? "", "base64url").toString());
    } catch {
      return {};
    }
  };
  const authed = (req: Request) => {
    const c = claims(req);
    return c.sub && c.exp && c.exp * 1000 > Date.now() ? c : undefined;
  };
  const json = (v: unknown, status = 200) => Response.json(v, { status });
  const refreshToken = () => {
    const rt = `rt_${++state.seq}`;
    state.live.add(rt);
    return rt;
  };

  const server = Bun.serve({
    port,
    async fetch(req) {
      const url = new URL(req.url);
      const body = req.method === "POST" ? await req.json().catch(() => undefined) : undefined;
      if (!url.pathname.startsWith("/__")) calls.push({ method: req.method, path: url.pathname, body, auth: req.headers.get("authorization") ?? undefined });

      if (url.pathname === "/__calls") return json({ calls });
      if (url.pathname === "/__state") {
        const b = (body ?? {}) as Record<string, unknown>;
        if (Array.isArray(b.orgs)) state.orgs = b.orgs as Org[];
        if (typeof b.tokenTtlS === "number") state.tokenTtlS = b.tokenTtlS;
        if (b.revoke) state.live.clear();
        return json({ ok: true });
      }

      if (url.pathname === "/user_management/authorize") {
        const back = new URL(url.searchParams.get("redirect_uri")!);
        const code = `code_${++state.seq}`;
        state.codes.set(code, url.searchParams.get("code_challenge_method") === "S256" ? (url.searchParams.get("code_challenge") ?? "") : "");
        back.searchParams.set("code", code);
        back.searchParams.set("state", url.searchParams.get("state") ?? "");
        return Response.redirect(back.toString(), 302);
      }
      if (url.pathname === "/auth/exchange") {
        const { code, codeVerifier } = (body ?? {}) as { code?: string; codeVerifier?: string };
        if (codeVerifier === undefined) return json({ error: "pkce_required" }, 400);
        const challenge = state.codes.get(code ?? "");
        state.codes.delete(code ?? "");
        if (!challenge || new Bun.CryptoHasher("sha256").update(codeVerifier).digest("base64url") !== challenge) return json({ error: "invalid code" }, 401);
        return json({ user: { id: "user_1", email: "ada@example.com", firstName: "Ada", lastName: null }, accessToken: token(), refreshToken: refreshToken() });
      }
      if (url.pathname === "/auth/refresh") {
        const { refreshToken: rt, organizationId } = (body ?? {}) as { refreshToken?: string; organizationId?: string };
        if (!rt || !state.live.delete(rt)) return json({ error: "invalid refresh token" }, 401);
        if (organizationId && !state.orgs.some((o) => o.organizationId === organizationId)) return json({ error: "not a member" }, 401);
        return json({ accessToken: token(organizationId), refreshToken: refreshToken() });
      }
      if (url.pathname === "/auth/orgs") {
        if (!authed(req)) return json({ error: "invalid or missing bearer token" }, 401);
        if (req.method === "GET") return json({ orgs: state.orgs.map((o) => ({ id: `om_${o.organizationId}`, ...o })) });
        const org = { organizationId: `org_${++state.seq}`, name: String((body as { name?: string }).name) };
        state.orgs.push(org);
        return json({ organizationId: org.organizationId });
      }
      return json({ error: "not_found" }, 404);
    },
  });
  return { server, url: `http://localhost:${server.port}` };
};

if (import.meta.main) {
  const { url } = startFakeEdge(Number(process.env.PORT ?? 4100));
  console.log(`fake edge and AuthKit on ${url}`);
}
