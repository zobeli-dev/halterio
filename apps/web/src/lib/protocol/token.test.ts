import { describe, expect, test } from "bun:test";
import { FakeClock } from "./testing";
import { createTokenSource, staticTokenSource, TokenError } from "./token";

const body = (clock: FakeClock, ttl = 300_000, n = 1) => ({
  accessToken: `jwt-${n}`,
  expiresAt: clock.now() + ttl,
  edgeHttp: "https://edge.example/",
  edgeWs: "wss://edge.example",
  user: { id: "user_1", email: "a@b.c", name: "Ada" },
  org: { id: "org_1", name: "Acme" },
});

function server(clock: FakeClock, respond: (n: number) => Response | Promise<Response>) {
  let calls = 0;
  const requests: { url: string; init?: RequestInit }[] = [];
  const fetch = (async (url: string, init?: RequestInit) => {
    calls++;
    requests.push({ url, init });
    return respond(calls);
  }) as unknown as typeof globalThis.fetch;
  return { fetch, requests, calls: () => calls, clock };
}

const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });

describe("token source", () => {
  test("fetches /api/token with the app header and keeps the token in memory", async () => {
    const clock = new FakeClock();
    const s = server(clock, (n) => json(body(clock, 300_000, n)));
    const tokens = createTokenSource({ fetch: s.fetch, clock });
    expect(tokens.peek()).toBeUndefined();
    const token = await tokens.get();
    expect(token.accessToken).toBe("jwt-1");
    expect(token.edgeHttp).toBe("https://edge.example");
    expect(token.org.id).toBe("org_1");
    expect(s.requests[0]?.url).toBe("/api/token");
    expect((s.requests[0]?.init?.headers as Record<string, string>)["x-halterio-app"]).toBe("1");
    expect((await tokens.get()).accessToken).toBe("jwt-1");
    expect(s.calls()).toBe(1);
    expect(tokens.peek()?.accessToken).toBe("jwt-1");
  });

  test("parallel callers share one request", async () => {
    const clock = new FakeClock();
    let release!: () => void;
    const gate = new Promise<void>((resolve) => (release = resolve));
    const s = server(clock, async (n) => {
      await gate;
      return json(body(clock, 300_000, n));
    });
    const tokens = createTokenSource({ fetch: s.fetch, clock });
    const all = Promise.all(Array.from({ length: 20 }, () => tokens.get()));
    release();
    const got = await all;
    expect(new Set(got.map((t) => t.accessToken))).toEqual(new Set(["jwt-1"]));
    expect(s.calls()).toBe(1);
  });

  test("refetches when under a minute is left", async () => {
    const clock = new FakeClock();
    const s = server(clock, (n) => json(body(clock, 300_000, n)));
    const tokens = createTokenSource({ fetch: s.fetch, clock });
    await tokens.get();
    await clock.advance(239_000);
    expect((await tokens.get()).accessToken).toBe("jwt-1");
    await clock.advance(2_000);
    expect((await tokens.get()).accessToken).toBe("jwt-2");
    expect(s.calls()).toBe(2);
  });

  test("invalidate forgets the token and a fetch that was in flight", async () => {
    const clock = new FakeClock();
    let release!: () => void;
    const gate = new Promise<void>((resolve) => (release = resolve));
    const s = server(clock, async (n) => {
      if (n === 1) await gate;
      return json(body(clock, 300_000, n));
    });
    const tokens = createTokenSource({ fetch: s.fetch, clock });
    const first = tokens.get();
    tokens.invalidate();
    const second = tokens.get();
    release();
    expect((await first).accessToken).toBe("jwt-1");
    expect((await second).accessToken).toBe("jwt-2");
    expect(tokens.peek()?.accessToken).toBe("jwt-2");
  });

  test("401 is signed out and tells the listener; 409, 502 and a failed fetch are told apart", async () => {
    const clock = new FakeClock();
    const messages: string[] = [];
    const cases: [Response | Error, string][] = [
      [json({ error: "signed_out", message: "Your session ended. Sign in again." }, 401), "signedOut"],
      [json({ error: "no_workspace", message: "Pick a workspace first." }, 409), "noWorkspace"],
      [json({ error: "unreachable", message: "x" }, 502), "network"],
      [json({ error: "unavailable", message: "x" }, 503), "unavailable"],
      [new TypeError("Failed to fetch"), "network"],
      [json({ nothing: true }), "unavailable"],
    ];
    for (const [answer, code] of cases) {
      const fetch = (async () => {
        if (answer instanceof Error) throw answer;
        return answer;
      }) as unknown as typeof globalThis.fetch;
      const tokens = createTokenSource({ fetch, clock, onSignedOut: (m) => messages.push(m) });
      const error = await tokens.get().catch((e: unknown) => e);
      expect(error).toBeInstanceOf(TokenError);
      expect((error as TokenError).code).toBe(code as never);
    }
    expect(messages).toEqual(["Your session ended. Sign in again."]);
  });

  test("a failed fetch is not cached", async () => {
    const clock = new FakeClock();
    const s = server(clock, (n) => (n === 1 ? json({ error: "unreachable", message: "x" }, 502) : json(body(clock))));
    const tokens = createTokenSource({ fetch: s.fetch, clock });
    await tokens.get().catch(() => {});
    expect((await tokens.get()).accessToken).toBe("jwt-1");
  });

  test("the rig's static source never expires", async () => {
    const tokens = staticTokenSource({ accessToken: "rig-user@rig-org", edgeHttp: "http://e", edgeWs: "ws://e", user: { id: "rig-user", email: "" }, org: { id: "rig-org", name: "Rig" } });
    tokens.invalidate();
    expect((await tokens.get()).accessToken).toBe("rig-user@rig-org");
  });
});
