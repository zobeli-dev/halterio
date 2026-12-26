import { env, SELF } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { AUTH_USER_HEADER } from "../../src/env";
import { call, newUser, userBearer } from "./cloud-helpers";

// E-01 (docs/security/account-remote-review.md): any signed-in user could
// host HTML on the edge's origin through the blob and chat2 sidecars.
const expectInert = (response: Response, type: string) => {
  expect(response.headers.get("content-type")).toBe(type);
  expect(response.headers.get("x-content-type-options")).toBe("nosniff");
  expect(response.headers.get("content-security-policy")).toBe("sandbox; default-src 'none'");
  expect(response.headers.get("content-disposition")).toBe("attachment");
};

const fetchPut = async (path: string, bearer: string, body: string, type: string) => {
  const res = await SELF.fetch(`https://edge.test${path}`, {
    method: "PUT",
    headers: { authorization: bearer, "content-type": type },
    body
  });
  expect(res.status).toBe(200);
  await res.arrayBuffer();
};

describe("blob sidecar", () => {
  it("serves an uploaded page as bytes, never as HTML", async () => {
    const bearer = userBearer(newUser());
    await fetchPut("/blob/chat-1/part-1", bearer, "<script>alert(1)</script>", "text/html");
    const res = await call("GET", "/blob/chat-1/part-1", bearer);
    expect(res.status).toBe(200);
    expectInert(res, "application/octet-stream");
    expect(await res.text()).toBe("<script>alert(1)</script>");
  });

  it("keeps the types the engine uploads", async () => {
    const bearer = userBearer(newUser());
    await fetchPut("/blob/chat-1/tool-1", bearer, "full output", "text/plain; charset=utf-8");
    await fetchPut("/blob/chat-1/tool-1.diff", bearer, '{"a":1}', "application/json");
    const text = await call("GET", "/blob/chat-1/tool-1", bearer);
    expectInert(text, "text/plain; charset=utf-8");
    expect(await text.text()).toBe("full output");
    const diff = await call("GET", "/blob/chat-1/tool-1.diff", bearer);
    expectInert(diff, "application/json");
    expect(await diff.json()).toEqual({ a: 1 });
  });
});

describe("chat2 tail and diff sidecars", () => {
  it("serve an uploaded page as bytes, never as HTML", async () => {
    const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/inert-${crypto.randomUUID()}`));
    for (const path of ["/tail", "/diff"]) {
      const up = await stub.fetch(`https://chat${path}`, {
        method: "PUT",
        headers: { [AUTH_USER_HEADER]: "user", "content-type": "text/html" },
        body: "<script>alert(1)</script>"
      });
      expect(up.status).toBe(200);
      await up.arrayBuffer();
      const res = await stub.fetch(`https://chat${path}`, { headers: { [AUTH_USER_HEADER]: "user" } });
      expect(res.status).toBe(200);
      expectInert(res, "application/octet-stream");
      await res.arrayBuffer();
    }
  });

  it("keep JSON as JSON", async () => {
    const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/inert-${crypto.randomUUID()}`));
    const up = await stub.fetch("https://chat/tail", {
      method: "PUT",
      headers: { [AUTH_USER_HEADER]: "user", "content-type": "application/json" },
      body: '{"tail":[]}'
    });
    await up.arrayBuffer();
    const res = await stub.fetch("https://chat/tail", { headers: { [AUTH_USER_HEADER]: "user" } });
    expectInert(res, "application/json");
    expect(await res.json()).toEqual({ tail: [] });
  });
});
