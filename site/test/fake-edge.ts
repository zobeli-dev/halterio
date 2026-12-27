// A stand-in for the edge and WorkOS AuthKit, for account.test.ts and for trying the
// account page by hand (bun test/fake-edge.ts, then run the site with
// ACCOUNT_EDGE=http://localhost:4100 WORKOS_API_BASE=http://localhost:4100).
//
//   GET  /user_management/authorize   signs the configured user straight in
//   POST /auth/exchange               needs the code's PKCE verifier, as the real edge does
//   POST /auth/refresh, GET|POST /auth/orgs
//   GET|POST /account/deletion, GET /account/deletion/{id}
//   POST /__state                     {orgs?, tokenTtlS?, revoke?, signInAs?, machines?, deletion?, deletionState?}
//   GET  /__calls                     what the site sent

interface Org {
  organizationId: string;
  name: string;
}

export interface Machine {
  id: string;
  kind: "computer" | "sandbox" | "session";
  name: string;
  provider: string;
  providerId?: string;
  workspace?: string;
  running: boolean;
  keepable: boolean;
}

export const MACHINES: Machine[] = [
  { id: "cc-1", kind: "computer", name: "workbench", provider: "Boat", providerId: "sbx_7f21c0", workspace: "Personal", running: true, keepable: true },
  { id: "sb-1", kind: "sandbox", name: "Cloud sandbox tests", provider: "Sprites", providerId: "halterio-sb-19aa", workspace: "Acme", running: false, keepable: true },
  { id: "cloud-1", kind: "session", name: "Cloud chat on acme/app", provider: "Boat", providerId: "sbx_02d9e4", workspace: "Personal", running: false, keepable: false },
];

export const startFakeEdge = (port = 0) => {
  const state = {
    orgs: [{ organizationId: "org_one", name: "Personal" }] as Org[],
    tokenTtlS: 300,
    /** Refresh tokens still good, and whose they are (each refresh rotates it). */
    live: new Map<string, string>(),
    /** The `code_challenge` each code was asked for with. A code works once. */
    codes: new Map<string, string>(),
    seq: 0,
    /** Who the next sign-in is. */
    signInAs: "user_1",
    who: new Map<string, string>(),
    /** `off`: accounts can't be deleted at this edge yet. */
    deletion: "off" as "off" | "on" | "down" | "busy" | "under_way" | "unsure" | "broken",
    machines: [] as Machine[],
    deletionState: { state: "running" } as Record<string, unknown>,
    /** Accounts that are deleted. */
    deleted: false,
  };
  const calls: { method: string; path: string; body?: unknown; auth?: string; query?: Record<string, string> }[] = [];
  /** Trade a code in: whose sign-in it was. */
  const spend = (code: string | undefined, verifier: string | undefined): string | undefined => {
    const challenge = state.codes.get(code ?? "");
    state.codes.delete(code ?? "");
    return challenge && verifier && new Bun.CryptoHasher("sha256").update(verifier).digest("base64url") === challenge ? state.who.get(code!) : undefined;
  };

  const b64 = (v: unknown) => Buffer.from(JSON.stringify(v)).toString("base64url");
  const token = (who: string, org?: string) =>
    `${b64({ alg: "none" })}.${b64({ sub: who, exp: Math.floor(Date.now() / 1000) + state.tokenTtlS, ...(org ? { org_id: org } : {}) })}.sig`;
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
    return c.sub && c.exp && c.exp * 1000 > Date.now() && !state.deleted ? c : undefined;
  };
  const json = (v: unknown, status = 200) => Response.json(v, { status });
  const refreshToken = (who: string) => {
    const rt = `rt_${++state.seq}`;
    state.live.set(rt, who);
    return rt;
  };
  const PEOPLE: Record<string, object> = {
    user_1: { email: "ada@example.com", firstName: "Ada", lastName: null },
    user_2: { email: "bo@example.com", firstName: "Bo", lastName: null },
  };

  const server = Bun.serve({
    port,
    async fetch(req) {
      const url = new URL(req.url);
      const body = req.method === "POST" ? await req.json().catch(() => undefined) : undefined;
      if (!url.pathname.startsWith("/__")) calls.push({ method: req.method, path: url.pathname, body, auth: req.headers.get("authorization") ?? undefined, query: Object.fromEntries(url.searchParams) });

      if (url.pathname === "/__calls") return json({ calls });
      if (url.pathname === "/__state") {
        const b = (body ?? {}) as Record<string, unknown>;
        if (Array.isArray(b.orgs)) state.orgs = b.orgs as Org[];
        if (typeof b.tokenTtlS === "number") state.tokenTtlS = b.tokenTtlS;
        if (b.revoke) state.live.clear();
        for (const key of ["signInAs", "deletion", "machines", "deletionState", "deleted"] as const) if (b[key] !== undefined) Object.assign(state, { [key]: b[key] });
        return json({ ok: true });
      }

      if (url.pathname === "/user_management/authorize") {
        const back = new URL(url.searchParams.get("redirect_uri")!);
        const code = `code_${++state.seq}`;
        state.who.set(code, state.signInAs);
        state.codes.set(code, url.searchParams.get("code_challenge_method") === "S256" ? (url.searchParams.get("code_challenge") ?? "") : "");
        back.searchParams.set("code", code);
        back.searchParams.set("state", url.searchParams.get("state") ?? "");
        return Response.redirect(back.toString(), 302);
      }
      if (url.pathname === "/auth/exchange") {
        const { code, codeVerifier } = (body ?? {}) as { code?: string; codeVerifier?: string };
        if (codeVerifier === undefined) return json({ error: "pkce_required" }, 400);
        const who = spend(code, codeVerifier);
        if (!who) return json({ error: "invalid code" }, 401);
        return json({ user: { id: who, ...PEOPLE[who] }, accessToken: token(who), refreshToken: refreshToken(who) });
      }
      if (url.pathname === "/auth/refresh") {
        const { refreshToken: rt, organizationId } = (body ?? {}) as { refreshToken?: string; organizationId?: string };
        const who = state.live.get(rt ?? "");
        if (!who || !state.live.delete(rt!)) return json({ error: "invalid refresh token" }, 401);
        if (organizationId && !state.orgs.some((o) => o.organizationId === organizationId)) return json({ error: "not a member" }, 401);
        return json({ accessToken: token(who, organizationId), refreshToken: refreshToken(who) });
      }
      if (url.pathname === "/auth/orgs") {
        if (!authed(req)) return json({ error: "invalid or missing bearer token" }, 401);
        if (req.method === "GET") return json({ orgs: state.orgs.map((o) => ({ id: `om_${o.organizationId}`, ...o })) });
        const org = { organizationId: `org_${++state.seq}`, name: String((body as { name?: string }).name) };
        state.orgs.push(org);
        return json({ organizationId: org.organizationId });
      }
      if (url.pathname.startsWith("/account/deletion")) {
        if (state.deletion === "off") return json({ error: "not_found" }, 404);
        if (state.deletion === "down") return json({ error: "unavailable", message: "Your account couldn’t be deleted just now. Try again." }, 503);
        if (url.pathname !== "/account/deletion") return json(state.deletionState);
        if (!authed(req)) return json({ error: "unauthenticated" }, 401);
        const { machines } = state;
        if (req.method === "GET") return json({ machines });
        const { confirm, code, codeVerifier, keep, delete: remove, id } = body as { confirm?: string; code?: string; codeVerifier?: string; keep: string[]; delete: string[]; id: string };
        if (confirm !== "delete my account") return json({ error: "bad_request" }, 400);
        if (state.deletion === "unsure") return json({ error: "unsure", message: "It isn’t clear yet." }, 503);
        // Something in front of the edge answered.
        if (state.deletion === "broken") return new Response("<h1>524</h1>", { status: 524 });
        if (state.deletion !== "on") return json({ error: state.deletion, message: "Try again in a few minutes." }, 409);
        if (!machines.every((m) => (m.keepable && keep.includes(m.id)) !== remove.includes(m.id))) return json({ error: "machines", message: "Say for each.", machines }, 409);
        if (spend(code, codeVerifier) !== claims(req).sub) return json({ error: "sign_in_again", message: "Sign in again to delete your account." }, 403);
        state.deleted = true;
        return json({ id }, 202);
      }
      return json({ error: "not_found" }, 404);
    },
  });
  return { server, url: `http://localhost:${server.port}` };
};

if (import.meta.main) {
  const { url } = startFakeEdge(Number(process.env.PORT ?? 4100));
  // The page for deleting an account, with something to ask about.
  await fetch(`${url}/__state`, { method: "POST", body: JSON.stringify({ deletion: "on", machines: MACHINES }) });
  console.log(`fake edge and AuthKit on ${url}`);
}
