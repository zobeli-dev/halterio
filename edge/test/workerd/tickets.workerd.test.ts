import { SELF } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { TICKET_TTL_MS } from "../../src/tickets";

/** Dev auth: the bearer `user@org` is that user, signed in to that org. */
const bearer = (user: string, org = "org1") => ({ authorization: `Bearer ${user}@${org}` });
const runner = (user: string) => ({ authorization: `Bearer runner:${user}@org1:cloud-x` });
const user = () => `tkt-${crypto.randomUUID().slice(0, 8)}`;

const mint = (path: string, headers: Record<string, string>) =>
  SELF.fetch("https://edge.test/ticket", {
    method: "POST",
    headers: { ...headers, "content-type": "application/json" },
    body: JSON.stringify({ path })
  });
const ticketFor = async (path: string, u: string, org = "org1"): Promise<string> => {
  const res = await mint(path, bearer(u, org));
  expect(res.status, await res.clone().text()).toBe(200);
  const body = (await res.json()) as { ticket: string; expiresAt: number };
  expect(body.ticket).toMatch(/^t1\.[0-9a-f]{32}\.[A-Za-z0-9_-]{43}$/);
  expect(body.expiresAt).toBeLessThanOrEqual(Date.now() + TICKET_TTL_MS + 1_000);
  expect(TICKET_TTL_MS).toBeLessThanOrEqual(60_000);
  return body.ticket;
};
const upgrade = (pathAndQuery: string, headers: Record<string, string> = {}) =>
  SELF.fetch(`https://edge.test${pathAndQuery}`, { headers: { ...headers, upgrade: "websocket" } });
const close = (res: Response) => {
  res.webSocket?.accept();
  res.webSocket?.close();
};

describe("connection tickets", () => {
  it("open a device socket once, in place of the token", async () => {
    const u = user();
    const ticket = await ticketFor(`/device/${u}-mac/ws`, u);
    // The device's host joins with the same user (its own token), so the client join is the owner's.
    const host = await upgrade(`/device/${u}-mac/ws?role=host`, bearer(u));
    expect(host.status).toBe(101);
    const first = await upgrade(`/device/${u}-mac/ws?role=client&connId=c1&ticket=${ticket}`);
    expect(first.status).toBe(101);
    close(first);
    const again = await upgrade(`/device/${u}-mac/ws?role=client&connId=c2&ticket=${ticket}`);
    expect(again.status).toBe(401);
    close(host);
  });

  it("open the registry socket of the token's org only", async () => {
    const u = user();
    const ticket = await ticketFor("/registry/org1/ws", u);
    const res = await upgrade(`/registry/org1/ws?device=web-12345678&ticket=${ticket}`);
    expect(res.status).toBe(101);
    close(res);
    // A ticket for another org's registry isn't minted.
    expect((await mint("/registry/org2/ws", bearer(u))).status).toBe(400);
  });

  it("are bound to their path, and burned by a try on another one", async () => {
    const u = user();
    const ticket = await ticketFor(`/device/${u}-a/ws`, u);
    expect((await upgrade(`/device/${u}-b/ws?role=client&ticket=${ticket}`)).status).toBe(401);
    expect((await upgrade(`/device/${u}-a/ws?role=client&ticket=${ticket}`)).status).toBe(401);
  });

  it("carry their user: another user's device room stays closed", async () => {
    const owner = user();
    const other = user();
    const host = await upgrade(`/device/${owner}-mac/ws?role=host`, bearer(owner));
    expect(host.status).toBe(101);
    const ticket = await ticketFor(`/device/${owner}-mac/ws`, other);
    expect((await upgrade(`/device/${owner}-mac/ws?role=client&ticket=${ticket}`)).status).toBe(403);
    // A ticket's secret under another user's room is nobody's.
    const mine = await ticketFor(`/device/${owner}-mac/ws`, owner);
    const theirs = await ticketFor(`/device/${owner}-mac/ws`, other);
    const forged = `t1.${mine.split(".")[1]}.${theirs.split(".")[2]}`;
    expect((await upgrade(`/device/${owner}-mac/ws?role=client&ticket=${forged}`)).status).toBe(401);
    close(host);
  });

  it("only stand in for the bearer on an upgrade, and only for user tokens", async () => {
    const u = user();
    const ticket = await ticketFor(`/device/${u}-mac/ws`, u);
    expect((await SELF.fetch(`https://edge.test/account/devices?ticket=${ticket}`)).status).toBe(401);
    expect((await SELF.fetch(`https://edge.test/device/${u}-mac/status?ticket=${ticket}`)).status).toBe(401);
    expect((await mint(`/device/${u}-mac/ws`, runner(u))).status).toBe(403);
    expect((await mint("/account/devices", bearer(u))).status).toBe(400);
    expect((await mint("/device/../ws", bearer(u))).status).toBe(400);
    expect((await SELF.fetch("https://edge.test/ticket", { method: "POST", body: "{}" })).status).toBe(401);
    expect((await upgrade(`/device/${u}-mac/ws?role=client&ticket=t1.nonsense`)).status).toBe(401);
  });

  it("leave the old `?token=` upgrade working", async () => {
    const u = user();
    const res = await upgrade(`/registry/org1/ws?device=web-12345678&token=${u}@org1`);
    expect(res.status).toBe(101);
    close(res);
  });
});
