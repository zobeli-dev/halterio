/**
 * The Halterio bot's vault calls (docs/design/halterio-bot.md §11.5): the
 * edge's own sealed secrets (Linear app tokens), the GitHub user behind a
 * person's connection, and reply tokens for one repository.
 */
import { env } from "cloudflare:workers";
import { afterEach, describe, expect, it, vi } from "vitest";
import { GITHUB_USER_URL } from "../../src/providers/github";
import { connectGithub, githubConnectRoutes, json, mockUpstream, userCaller, value, vault } from "./helpers";

afterEach(() => vi.restoreAllMocks());

const mintUrl = (id: number) => `https://api.github.com/app/installations/${id}/access_tokens`;

describe("system secrets", () => {
  it("seal under the KEK and open only under the same purpose", async () => {
    const envelope = value(await vault().sealSystem("bot:linear:org-1", "lin_oauth_SECRET"));
    expect(envelope).toMatch(/^v2\./);
    expect(envelope).not.toContain("lin_oauth_SECRET");
    expect(value(await vault().openSystem("bot:linear:org-1", envelope))).toEqual({ plaintext: "lin_oauth_SECRET" });
    const other = await vault().openSystem("bot:linear:org-2", envelope);
    expect(other.ok).toBe(false);
  });

  it("hand back a fresh envelope for one sealed under the previous key", async () => {
    const old = vault({ VAULT_KEK: env.VAULT_KEK_PREVIOUS, VAULT_KEK_PREVIOUS: undefined });
    const envelope = value(await old.sealSystem("bot:x", "s3cret"));
    const opened = value(await vault().openSystem("bot:x", envelope));
    expect(opened.plaintext).toBe("s3cret");
    expect(opened.resealed).toBeDefined();
    expect(value(await vault().openSystem("bot:x", opened.resealed!))).toEqual({ plaintext: "s3cret" });
  });

  it("refuse a bad purpose and follow the kill switch", async () => {
    expect((await vault().sealSystem("has space", "x")).ok).toBe(false);
    const off = await vault({ VAULT_DISABLED: "1" }).sealSystem("bot:x", "x");
    expect(off.ok ? 0 : off.status).toBe(503);
  });
});

describe("githubIdentity", () => {
  it("answers the connected user's numeric id and login", async () => {
    const caller = userCaller(`user_${crypto.randomUUID()}`);
    mockUpstream({ ...githubConnectRoutes(), [GITHUB_USER_URL]: () => json({ login: "octocat", id: 583231 }) });
    await connectGithub(caller, "cloud-x");
    expect(value(await vault().githubIdentity(caller))).toEqual({ id: 583231, login: "octocat" });
  });

  it("is not_found without a GitHub connection, and refuses runners", async () => {
    const caller = userCaller(`user_${crypto.randomUUID()}`);
    const none = await vault().githubIdentity(caller);
    expect(none.ok ? "" : none.error).toBe("not_found");
    const runner = await vault().githubIdentity({ ...caller, kind: "runner", deviceId: "cloud-1" });
    expect(runner.ok ? "" : runner.error).toBe("forbidden");
  });
});

describe("botGithubToken", () => {
  it("mints for one repository with issues and pull requests only", async () => {
    const upstream = mockUpstream({
      [mintUrl(77)]: () => json({ token: "ghs_reply", expires_at: new Date(Date.now() + 3_600_000).toISOString() }, 201)
    });
    const token = value(await vault().botGithubToken(77, "acme/app"));
    expect(token.token).toBe("ghs_reply");
    const body = JSON.parse(upstream.calls[0]!.body) as Record<string, unknown>;
    expect(body).toEqual({ repositories: ["app"], permissions: { issues: "write", pull_requests: "write", metadata: "read" } });
  });

  it("refuses a bad repository and says so when the App is gone", async () => {
    expect((await vault().botGithubToken(77, "not a repo")).ok).toBe(false);
    mockUpstream({ [mintUrl(78)]: () => json({ message: "Not Found" }, 404) });
    const gone = await vault().botGithubToken(78, "acme/app");
    expect(gone.ok ? "" : gone.error).toBe("not_found");
  });
});
