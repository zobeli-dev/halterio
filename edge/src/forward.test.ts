import { describe, expect, it } from "vitest";
import type { Verified } from "./auth";
import { RUNNER_SIGN_IN } from "./ended-sessions";
import { forward } from "./forward";

const capture = () => {
  const seen: Request[] = [];
  const ns = {
    idFromName: (name: string) => name,
    get: () => ({ fetch: async (request: Request) => (seen.push(request), new Response("ok")) })
  } as unknown as DurableObjectNamespace;
  return { ns, seen };
};

// E-02 (docs/security/account-remote-review.md): a WebSocket's `?token=`
// stops at the Worker; the Durable Object's request (and its invocation
// log) never carries it.
describe("forward", () => {
  it("drops ?token= from the URL the room sees, keeping the rest", async () => {
    const { ns, seen } = capture();
    const request = new Request("https://edge.test/chat2/c1/ws?token=secret&device=d1", { headers: { upgrade: "websocket" } });
    await forward(ns, "chat2/c1", request, { userId: "u1", kind: "user" }, "/ws");
    const url = new URL(seen[0]!.url);
    expect(url.searchParams.get("token")).toBeNull();
    expect(url.searchParams.get("device")).toBe("d1");
    expect(url.pathname).toBe("/ws");
  });

  it("drops it from an explicit search too", async () => {
    const { ns, seen } = capture();
    const request = new Request("https://edge.test/device/d1/ws", { headers: { upgrade: "websocket" } });
    await forward(ns, "d2/d1", request, { userId: "u1", kind: "user" }, "/ws", "?role=client&token=secret");
    expect(new URL(seen[0]!.url).search).toBe("?role=client");
  });

  it("says which sign-in is behind it, also when the token names none", async () => {
    const { ns, seen } = capture();
    const signIn = async (auth: Verified) => {
      await forward(ns, "d2/d1", new Request("https://edge.test/device/d1/ws", { headers: { "x-halterio-session": "mine" } }), auth, "/ws");
      return seen.at(-1)!.headers.get("x-halterio-session");
    };
    expect(await signIn({ userId: "u1", kind: "user", sessionId: "s1" })).toBe("s1");
    for (const sessionId of [undefined, "", "not a name", RUNNER_SIGN_IN]) expect(await signIn({ userId: "u1", kind: "user", ...(sessionId === undefined ? {} : { sessionId }) })).toBe(RUNNER_SIGN_IN);
    // A machine's device says it already.
    expect(await signIn({ userId: "u1", kind: "runner", deviceId: "m1" })).toBeNull();
  });
});
