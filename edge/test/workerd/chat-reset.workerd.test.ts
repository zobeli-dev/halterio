import { env } from "cloudflare:test";
import { expect, it } from "vitest";
import { AUTH_USER_HEADER } from "../../src/env";

// E-05 (docs/security/account-remote-review.md): a chat2 /reset used to drop
// the room's owner with the rest of `meta`, so the next caller from any
// account could claim the chat id.
it("keeps the room's owner across a reset", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/reset-${crypto.randomUUID()}`));
  const as = (user: string, path: string, method = "GET", body?: string) =>
    stub.fetch(`https://chat${path}`, { method, headers: { [AUTH_USER_HEADER]: user }, body });
  const status = async (response: Promise<Response>) => {
    const r = await response;
    await r.arrayBuffer();
    return r.status;
  };
  expect([
    await status(as("alice", "/tail", "PUT", '{"tail":[]}')),
    await status(as("mallory", "/reset", "POST")),
    await status(as("alice", "/reset", "POST")),
    // Another account dialing first after the reset still can't claim it…
    await status(as("mallory", "/tail", "PUT", '{"tail":[]}')),
    await status(as("mallory", "/stats")),
    // …and the data is gone, the owner isn't.
    await status(as("alice", "/tail")),
    await status(as("alice", "/stats"))
  ]).toEqual([200, 403, 200, 403, 403, 404, 200]);
});
