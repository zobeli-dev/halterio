import { describe, expect, it, vi } from "vitest";
import type { Env } from "./env";
import { rateLimited } from "./rate-limits";

/** Limiters that let `allow` calls through per key. */
const limiters = (allow: number) => {
  const seen: Array<[string, string]> = [];
  const limiter = (name: string) => {
    const counts = new Map<string, number>();
    return {
      limit: async ({ key }: { key: string }) => {
        seen.push([name, key]);
        counts.set(key, (counts.get(key) ?? 0) + 1);
        return { success: counts.get(key)! <= allow };
      }
    };
  };
  return { env: { RATE_SIGN_IN: limiter("sign-in"), RATE_WORKSPACES: limiter("workspace") } as unknown as Env, seen };
};
const ask = (env: Env, method: string, path: string, ip = "203.0.113.1") => {
  const request = new Request(`https://edge.example${path}`, { method, headers: { "cf-connecting-ip": ip } });
  return rateLimited(request, env, new URL(request.url));
};

describe("rate limits (E-08)", () => {
  it("answer 429 past the limit, per address", async () => {
    const { env } = limiters(2);
    expect(await ask(env, "POST", "/auth/exchange")).toBeUndefined();
    expect(await ask(env, "POST", "/auth/refresh")).toBeUndefined();
    const over = await ask(env, "POST", "/auth/exchange/");
    expect(over?.status).toBe(429);
    expect(over?.headers.get("retry-after")).toBe("60");
    expect(await over?.json()).toEqual({ error: "Too many requests. Try again in a minute." });
    expect(await ask(env, "POST", "/auth/exchange", "203.0.113.2")).toBeUndefined();
  });

  it("cover what answers before a sign-in is checked, and making workspaces", async () => {
    const { env, seen } = limiters(100);
    for (const [method, path] of [
      ["POST", "/auth/exchange"],
      ["POST", "/auth/sign-out"],
      ["GET", "/auth/mobile/start"],
      ["POST", "/runner/token"],
      ["POST", "/runner/enroll"],
      ["POST", "/auth/orgs"],
      ["GET", "/auth/orgs"],
      ["POST", "/runner/heartbeat"],
      ["GET", "/registry/org1/ws"],
      ["GET", "/healthz"]
    ] as const) await ask(env, method, path);
    expect(seen.map(([name]) => name)).toEqual(["sign-in", "sign-in", "sign-in", "sign-in", "sign-in", "workspace"]);
  });

  it("let people in when the limiter is missing or down", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    expect(await ask({} as Env, "POST", "/auth/exchange")).toBeUndefined();
    const down = { RATE_SIGN_IN: { limit: async () => { throw new Error("down"); } } } as unknown as Env;
    expect(await ask(down, "POST", "/auth/exchange")).toBeUndefined();
    vi.restoreAllMocks();
  });
});
