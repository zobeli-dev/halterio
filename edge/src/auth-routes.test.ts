import { afterEach, describe, expect, it, vi } from "vitest";
import { MAX_ORGS_PER_USER, handleAuthRoute } from "./auth-routes";
import type { Env } from "./env";
import { revokeSession } from "./workos";

// The phone apps' sign-in (docs/design/mobile-app.md §4.10): start with PKCE,
// come back through the paste-code callback, exchange with the verifier.

const env = { WORKOS_CLIENT_ID: "client_test", WORKOS_API_KEY: "sk_test", AUTH_MODE: "workos" } as Env;
const EDGE = "https://edge.example";
const STATE = "abcdefghijklmnop0123";
const CHALLENGE = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

const get = (path: string): Promise<Response | undefined> => {
  const url = new URL(`${EDGE}${path}`);
  return handleAuthRoute(new Request(url), env, url);
};

afterEach(() => vi.unstubAllGlobals());

describe("GET /auth/mobile/start", () => {
  it("sends the browser to WorkOS with the challenge and the paste-code redirect", async () => {
    const res = await get(`/auth/mobile/start?state=${STATE}&challenge=${CHALLENGE}`);
    expect(res?.status).toBe(302);
    const to = new URL(res!.headers.get("location")!);
    expect(to.origin + to.pathname).toBe("https://api.workos.com/user_management/authorize");
    expect(Object.fromEntries(to.searchParams)).toEqual({
      response_type: "code",
      client_id: "client_test",
      redirect_uri: `${EDGE}/auth/cli/callback`,
      provider: "authkit",
      state: `m.${STATE}`,
      code_challenge: CHALLENGE,
      code_challenge_method: "S256"
    });
  });

  it("refuses a state or challenge of the wrong shape", async () => {
    expect((await get(`/auth/mobile/start?state=short&challenge=${CHALLENGE}`))?.status).toBe(400);
    expect((await get(`/auth/mobile/start?state=${STATE}&challenge=nope`))?.status).toBe(400);
    expect((await get(`/auth/mobile/start?state=${STATE}%22&challenge=${CHALLENGE}`))?.status).toBe(400);
  });

  it("answers 501 without a WorkOS key", async () => {
    const url = new URL(`${EDGE}/auth/mobile/start?state=${STATE}&challenge=${CHALLENGE}`);
    const res = await handleAuthRoute(new Request(url), { ...env, WORKOS_API_KEY: undefined } as Env, url);
    expect(res?.status).toBe(501);
  });
});

describe("GET /auth/cli/callback", () => {
  it("hands a phone's code back to the app", async () => {
    const res = await get(`/auth/cli/callback?code=01CODE_abc&state=m.${STATE}`);
    expect(res?.status).toBe(200);
    const page = await res!.text();
    expect(page).toContain(`href="halterio://auth/callback?state=${STATE}&amp;code=01CODE_abc"`);
    expect(page).toContain("location.replace");
    // The paste-code page is the terminal's, not the phone's.
    expect(page).not.toContain('id="paste"');
  });

  it("tells the app when the person backed out", async () => {
    const page = await (await get(`/auth/cli/callback?error=access_denied&state=m.${STATE}`))!.text();
    expect(page).toContain(`halterio://auth/callback?state=${STATE}&amp;error=access_denied`);
  });

  it("never puts markup from the query into a phone's page", async () => {
    const res = await get(`/auth/cli/callback?code=%22%3E%3Cscript%3Ealert(1)%3C/script%3E&state=m.${STATE}`);
    expect(res?.status).toBe(400);
    expect(await res!.text()).not.toContain("alert(1)");
    const bad = await get(`/auth/cli/callback?code=ok&state=m.%3Cb%3E`);
    expect(bad?.status).toBe(400);
    expect(await bad!.text()).not.toContain("<b>");
  });

  it("still shows a terminal its code to paste", async () => {
    const page = await (await get(`/auth/cli/callback?code=01CODE&state=1f0c`))!.text();
    expect(page).toContain('<code id="paste">1f0c.01CODE</code>');
    expect(page).not.toContain("halterio://");
  });
});

describe("POST /auth/sign-out", () => {
  const dev = { ...env, AUTH_MODE: "dev" } as Env;
  const signOut = async (over: Partial<Env>, init: RequestInit) => {
    const url = new URL(`${EDGE}/auth/sign-out`);
    return (await handleAuthRoute(new Request(url, { method: "POST", ...init }), { ...dev, ...over } as Env, url))!;
  };

  it("needs a bearer or a refresh token", async () => {
    expect((await signOut({}, {})).status).toBe(401);
    expect((await signOut({}, { body: "{}" })).status).toBe(401);
  });

  it("ends the sign-in a refresh token belongs to", async () => {
    const ended: unknown[] = [];
    const rooms = {
      idFromName: (name: string) => name,
      get: (name: string) => ({
        fetch: async (to: string, init: RequestInit) => {
          ended.push([name, new URL(to).pathname, JSON.parse(String(init.body))]);
          return Response.json({ ok: true });
        }
      })
    };
    vi.stubGlobal("fetch", async () => Response.json({ access_token: "ada@org1#session_9", refresh_token: "rt_2" }));
    const res = await signOut({ REGISTRY_ROOMS: rooms as unknown as Env["REGISTRY_ROOMS"] }, { body: JSON.stringify({ refreshToken: "rt_1" }) });
    expect(res.status).toBe(200);
    expect(ended).toEqual([["acct1/ada", "/account-devices/end-session", { sid: "session_9" }]]);
  });

  it("is refused with a spent refresh token", async () => {
    vi.stubGlobal("fetch", async () => Response.json({ error: "invalid_grant" }, { status: 400 }));
    expect((await signOut({}, { body: JSON.stringify({ refreshToken: "rt_1" }) })).status).toBe(401);
  });
});

describe("POST /auth/refresh", () => {
  const refreshAs = async (sid: string, ended: boolean) => {
    const calls: string[] = [];
    vi.stubGlobal("fetch", async (to: string) => {
      calls.push(new URL(to).pathname);
      return Response.json({ access_token: `ada@org1#${sid}`, refresh_token: "rt_2" });
    });
    const rooms = { idFromName: (name: string) => name, get: () => ({ fetch: async () => Response.json({ ended }) }) };
    const url = new URL(`${EDGE}/auth/refresh`);
    const res = (await handleAuthRoute(
      new Request(url, { method: "POST", body: JSON.stringify({ refreshToken: "rt_1" }) }),
      { ...env, AUTH_MODE: "dev", REGISTRY_ROOMS: rooms } as unknown as Env,
      url
    ))!;
    return { status: res.status, body: await res.text(), calls };
  };

  it("gives a live sign-in its new tokens", async () => {
    const { status, body, calls } = await refreshAs("session_live", false);
    expect(status).toBe(200);
    expect(body).toContain("rt_2");
    expect(calls).toHaveLength(1);
  });

  it("gives an ended one nothing, and ends it at WorkOS (E-04)", async () => {
    const { status, body, calls } = await refreshAs("session_over", true);
    expect(status).toBe(401);
    expect(body).not.toContain("rt_2");
    expect(calls[1]).toBe("/user_management/sessions/revoke");
  });
});

describe("POST /auth/orgs", () => {
  it("makes no more workspaces for someone who is in as many as one account can have (E-08)", async () => {
    let memberships = MAX_ORGS_PER_USER;
    const posts: string[] = [];
    vi.stubGlobal("fetch", async (to: string, init?: RequestInit) => {
      if (init?.method === "POST") {
        posts.push(new URL(to).pathname);
        return Response.json({ id: "org_new" });
      }
      return Response.json({
        data: Array.from({ length: memberships }, (_, i) => ({ id: `om_${i}`, organization_id: `org_${i}`, organization_name: `W${i}`, status: "active", role: { slug: "admin" } }))
      });
    });
    const url = new URL(`${EDGE}/auth/orgs`);
    const create = () =>
      handleAuthRoute(
        new Request(url, { method: "POST", headers: { authorization: "Bearer ada@org1" }, body: JSON.stringify({ name: "New" }) }),
        { ...env, AUTH_MODE: "dev" } as Env,
        url
      );
    const refused = await create();
    expect(refused?.status).toBe(403);
    expect(await refused?.json()).toEqual({ error: "You’re in 20 workspaces already, the most one account can have." });
    expect(posts).toEqual([]);
    memberships--;
    expect((await create())?.status).toBe(200);
    expect(posts).toContain("/organizations");
  });
});

describe("WorkOS and ended sign-ins", () => {
  it("is done with one it ended or doesn't know, and is asked again after a failure", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const sent: unknown[] = [];
    let status = 200;
    vi.stubGlobal("fetch", async (to: string, init: RequestInit) => {
      sent.push([to, JSON.parse(String(init.body))]);
      return new Response("{}", { status });
    });
    expect(await revokeSession("sk_test", "session_1")).toBe(true);
    expect(sent).toEqual([["https://api.workos.com/user_management/sessions/revoke", { session_id: "session_1" }]]);
    for (const [answer, done] of [[404, true], [429, false], [401, false], [503, false]] as const) {
      status = answer;
      expect(await revokeSession("sk_test", "session_1"), String(answer)).toBe(done);
    }
    vi.stubGlobal("fetch", async () => { throw new Error("offline"); });
    expect(await revokeSession("sk_test", "session_1")).toBe(false);
    vi.restoreAllMocks();
  });
});

describe("POST /auth/exchange", () => {
  const exchange = async (body: unknown): Promise<{ status: number; sent?: Record<string, unknown> }> => {
    let sent: Record<string, unknown> | undefined;
    vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => {
      sent = JSON.parse(String(init.body)) as Record<string, unknown>;
      return Response.json({
        user: { id: "user_1", email: "a@example.com", first_name: null, last_name: null },
        access_token: "at",
        refresh_token: "rt"
      });
    });
    const url = new URL(`${EDGE}/auth/exchange`);
    const res = await handleAuthRoute(
      new Request(url, { method: "POST", body: JSON.stringify(body) }),
      env,
      url
    );
    return { status: res!.status, sent };
  };

  it("passes the PKCE verifier on to WorkOS", async () => {
    const verifier = "v".repeat(43);
    const { status, sent } = await exchange({ code: "01CODE", codeVerifier: verifier });
    expect(status).toBe(200);
    expect(sent).toMatchObject({ grant_type: "authorization_code", code: "01CODE", code_verifier: verifier });
  });

  it("never tries a code without its verifier", async () => {
    const { status, sent } = await exchange({ code: "01CODE" });
    expect(status).toBe(400);
    expect(sent).toBeUndefined();
  });

  it("refuses a verifier of the wrong shape", async () => {
    expect((await exchange({ code: "01CODE", codeVerifier: "short" })).status).toBe(400);
    expect((await exchange({ code: "01CODE", codeVerifier: 5 })).status).toBe(400);
  });
});
