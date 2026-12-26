import { describe, expect, it } from "vitest";
import { authorizeUrl, freshTimestamp, hmacSha256Hex, linearActivity, linearContext, parseAgentSessionEvent, verifyLinearSignature } from "./linear";

const body = new TextEncoder().encode('{"type":"AgentSessionEvent"}');

describe("Linear-Signature", () => {
  it("is the hex HMAC-SHA256 of the raw body", async () => {
    const sig = await hmacSha256Hex("whsec", body);
    expect(await verifyLinearSignature("whsec", body, sig)).toBe(true);
    expect(await verifyLinearSignature("whsec", body, sig.toUpperCase())).toBe(true);
    expect(await verifyLinearSignature("other", body, sig)).toBe(false);
    expect(await verifyLinearSignature("whsec", new TextEncoder().encode("{}"), sig)).toBe(false);
    expect(await verifyLinearSignature(undefined, body, sig)).toBe(false);
    expect(await verifyLinearSignature("whsec", body, null)).toBe(false);
  });

  it("webhookTimestamp within a minute", () => {
    const now = 1_800_000_000_000;
    expect(freshTimestamp({ webhookTimestamp: now - 59_000 }, now)).toBe(true);
    expect(freshTimestamp({ webhookTimestamp: now - 61_000 }, now)).toBe(false);
    expect(freshTimestamp({}, now)).toBe(false);
  });
});

describe("AgentSessionEvent", () => {
  const created = {
    type: "AgentSessionEvent",
    action: "created",
    organizationId: "org-1",
    webhookTimestamp: 1,
    agentSession: {
      id: "ses-1",
      creatorId: "usr-1",
      creator: { id: "usr-1", name: "Ada Lovelace" },
      issue: { id: "iss-1", identifier: "DAN-7", title: "Fix it", url: "https://linear.app/d/issue/DAN-7", team: { key: "DAN", name: "Daniel's" } },
      comment: { id: "cmt-1", body: "@Halterio fix the flaky test" }
    },
    previousComments: [{ body: "earlier", user: { name: "Bob" } }],
    guidance: "Be brief."
  };

  it("created: the creator sends, the comment asks", () => {
    expect(parseAgentSessionEvent(created)).toEqual({
      action: "created",
      organizationId: "org-1",
      agentSessionId: "ses-1",
      senderId: "usr-1",
      senderName: "Ada Lovelace",
      issue: { id: "iss-1", identifier: "DAN-7", title: "Fix it", url: "https://linear.app/d/issue/DAN-7", teamKey: "DAN", teamName: "Daniel's" },
      commentId: "cmt-1",
      commentBody: "@Halterio fix the flaky test",
      previousComments: [{ body: "earlier", author: "Bob" }],
      guidance: "Be brief."
    });
  });

  it("prompted: the activity's author and body (either shape)", () => {
    const a = parseAgentSessionEvent({ ...created, action: "prompted", agentActivity: { userId: "usr-2", content: { type: "prompt", body: "also the docs" } } });
    expect(a).toMatchObject({ action: "prompted", senderId: "usr-2", promptBody: "also the docs" });
    const b = parseAgentSessionEvent({ ...created, action: "prompted", agentActivity: { user: { id: "usr-3" }, body: "go" } });
    expect(b).toMatchObject({ senderId: "usr-3", promptBody: "go" });
    const stop = parseAgentSessionEvent({ ...created, action: "prompted", agentActivity: { userId: "u", signal: "stop" } });
    expect(stop?.stop).toBe(true);
  });

  it("anything else is not one", () => {
    expect(parseAgentSessionEvent({ ...created, type: "Issue" })).toBeUndefined();
    expect(parseAgentSessionEvent({ ...created, action: "removed" })).toBeUndefined();
    expect(parseAgentSessionEvent({ ...created, agentSession: {} })).toBeUndefined();
  });

  it("context: the issue, then comments without the prompting one", () => {
    const items = linearContext(
      { id: "i", identifier: "DAN-7", title: "Fix it", description: "It flakes" },
      [
        { id: "a", body: "first", author: "Bob" },
        { id: "cmt-1", body: "@Halterio fix it" }
      ],
      "cmt-1"
    );
    expect(items).toEqual([
      { label: "Issue DAN-7", text: "# Fix it\n\nIt flakes" },
      { label: "Comment", author: "Bob", text: "first" }
    ]);
  });
});

describe("OAuth", () => {
  it("the app install asks for actor=app and the agent scopes; the link for read", () => {
    const app = new URL(authorizeUrl({ clientId: "cid", redirectUri: "https://e/bot/linear/callback", state: "s", app: true }));
    expect(app.origin + app.pathname).toBe("https://linear.app/oauth/authorize");
    expect(app.searchParams.get("actor")).toBe("app");
    expect(app.searchParams.get("scope")).toBe("read,write,app:assignable,app:mentionable");
    const link = new URL(authorizeUrl({ clientId: "cid", redirectUri: "r", state: "s", app: false }));
    expect(link.searchParams.get("actor")).toBeNull();
    expect(link.searchParams.get("scope")).toBe("read");
  });
});

describe("events → activities (§11.5)", () => {
  it("map by type", () => {
    expect(linearActivity({ seq: 1, type: "started", sessionUrl: "https://a/s" }, "your Cloud computer")).toEqual({
      content: { type: "action", action: "Started a session", parameter: "your Cloud computer" },
      externalUrls: [{ label: "Open in Halterio", url: "https://a/s" }]
    });
    expect(linearActivity({ seq: 2, type: "progress", text: "Running tests" }, "x").content).toEqual({ type: "thought", body: "Running tests" });
    expect(linearActivity({ seq: 3, type: "question", text: "Which repo?" }, "x").content).toEqual({ type: "elicitation", body: "Which repo?" });
    const done = linearActivity({ seq: 4, type: "finished", text: "Fixed", pullRequestUrl: "https://github.com/a/b/pull/1", sessionUrl: "https://a/s" }, "x");
    expect(done.content).toEqual({ type: "response", body: "Fixed\n\nPull request: https://github.com/a/b/pull/1" });
    expect(done.externalUrls).toHaveLength(2);
    expect(linearActivity({ seq: 5, type: "failed", text: "No" }, "x").content).toEqual({ type: "error", body: "No" });
  });
});
