// The bot API over a mocked fetch: the routes and bodies it sends, the bot switched off
// (404) as "not available", and the GitHub link without a GitHub sign-in.

import { describe, expect, test } from "bun:test";
import { GITHUB_SIGN_IN_FIRST } from "../../apis/bot";
import type { Core } from "../core";
import { bot } from "./bot";
import type { LiveApiDeps } from "./deps";

interface Sent {
  method: string;
  url: string;
  auth?: string;
  body?: unknown;
}

type Reply = { status: number; body: unknown };

function harness(route: (method: string, path: string) => Reply) {
  const sent: Sent[] = [];
  const fetch = async (url: string, init: RequestInit = {}) => {
    const method = init.method ?? "GET";
    const headers = (init.headers ?? {}) as Record<string, string>;
    sent.push({ method, url, auth: headers.authorization, body: typeof init.body === "string" ? JSON.parse(init.body) : undefined });
    const reply = route(method, new URL(url).pathname);
    return new Response(JSON.stringify(reply.body), { status: reply.status, headers: { "content-type": "application/json" } });
  };
  const core = {
    options: {
      fetch,
      tokens: { get: async () => ({ accessToken: "bearer-1", edgeHttp: "https://edge.test", org: { id: "org_1" } }) },
    },
  } as unknown as Core;
  return { api: bot({ core } as unknown as LiveApiDeps), sent };
}

const NOT_FOUND: Reply = { status: 404, body: { error: "not_found", message: "Not found." } };

const SETTINGS = {
  intake: true,
  target: "cloud",
  linear: { available: true, links: [{ organizationId: "org-l", organizationName: "Zobeli", userId: "u-1", userName: "Dana", installed: true, linkedAt: 1 }] },
  github: { linked: { id: 7, login: "dana", linkedAt: 2 }, installUrl: "https://github.com/apps/halterio/installations/new" },
};

describe("the bot API", () => {
  test("reads the settings and tasks with the account's bearer, no workspace in the path", async () => {
    const { api, sent } = harness((method, path) => {
      if (path === "/bot/settings") return { status: 200, body: SETTINGS };
      if (path === "/bot/tasks")
        return {
          status: 200,
          body: {
            tasks: [
              { id: "tsk_1", source: "linear", title: "DAN-1 Fix", state: "running", computer: "cloud", createdAt: 1, updatedAt: 2, chatId: "c1" },
              { id: "tsk_2", source: "github", title: "a/b#1", state: "paused", computer: "dev-1", createdAt: 1, updatedAt: 2, pullRequestUrl: "https://github.com/a/b/pull/2" },
              { id: "tsk_3", source: "slack", title: "later", state: "running" },
            ],
          },
        };
      return NOT_FOUND;
    });
    const settings = await api.settings();
    expect(settings).toEqual({
      target: "cloud",
      linear: { available: true, links: [{ organizationId: "org-l", organizationName: "Zobeli", userId: "u-1", userName: "Dana", installed: true }] },
      github: { linked: { id: 7, login: "dana" }, installUrl: "https://github.com/apps/halterio/installations/new" },
    });
    const tasks = await api.tasks();
    expect(tasks.map((t) => [t.id, t.state])).toEqual([
      ["tsk_1", "running"],
      ["tsk_2", "other"],
    ]);
    expect(tasks[1]?.pullRequestUrl).toBe("https://github.com/a/b/pull/2");
    expect(sent.map((s) => `${s.method} ${s.url}`)).toEqual(["GET https://edge.test/bot/settings", "GET https://edge.test/bot/tasks"]);
    expect(sent.every((s) => s.auth === "Bearer bearer-1")).toBe(true);
  });

  test("the bot switched off is not available, not an error", async () => {
    const { api } = harness(() => NOT_FOUND);
    expect(await api.settings()).toBeNull();
    expect(await api.tasks()).toEqual([]);
    await expect(api.setTarget("cloud")).rejects.toThrow("Couldn’t change where tasks run");
    await expect(api.setTarget("cloud")).rejects.toThrow("aren’t available on Halterio’s servers yet");
  });

  test("an edge that says intake is off reads the same", async () => {
    const { api } = harness(() => ({ status: 200, body: { intake: false } }));
    expect(await api.settings()).toBeNull();
  });

  test("changes: PUT the target, open only Linear's page, unlink by source", async () => {
    const { api, sent } = harness((method, path) => {
      if (method === "PUT" && path === "/bot/settings") return { status: 200, body: { target: "dev-1" } };
      if (path === "/bot/linear/install") return { status: 200, body: { url: "https://linear.app/oauth/authorize?x=1" } };
      if (method === "DELETE" && path === "/bot/links/github") return { status: 200, body: { removed: 1 } };
      return NOT_FOUND;
    });
    await api.setTarget("dev-1");
    expect(await api.linearInstallUrl()).toBe("https://linear.app/oauth/authorize?x=1");
    await api.unlink("github");
    expect(sent.map((s) => `${s.method} ${new URL(s.url).pathname}`)).toEqual(["PUT /bot/settings", "GET /bot/linear/install", "DELETE /bot/links/github"]);
    expect(sent[0]?.body).toEqual({ target: "dev-1" });
  });

  test("a consent page that isn't Linear's is never handed on", async () => {
    const { api } = harness(() => ({ status: 200, body: { url: "https://evil.example/linear.app" } }));
    await expect(api.linearInstallUrl()).rejects.toThrow("Couldn’t connect Linear");
  });

  test("Link GitHub: linked, or sign in to GitHub first", async () => {
    let signedIn = false;
    const { api, sent } = harness(() => (signedIn ? { status: 200, body: { github: { id: 7, login: "dana" } } } : { status: 404, body: { error: "not_found", message: GITHUB_SIGN_IN_FIRST } }));
    expect(await api.linkGithub()).toEqual({ kind: "needsGithubSignIn" });
    signedIn = true;
    expect(await api.linkGithub()).toEqual({ kind: "linked", login: "dana" });
    expect(sent.map((s) => `${s.method} ${new URL(s.url).pathname}`)).toEqual(["POST /bot/links/github", "POST /bot/links/github"]);
  });

  test("the edge's own sentence is what a refusal says", async () => {
    const { api } = harness(() => ({ status: 400, body: { error: "bad_target", message: "That isn't one of your computers." } }));
    await expect(api.setTarget("dev-9")).rejects.toThrow("That isn’t one of your computers.");
  });
});
