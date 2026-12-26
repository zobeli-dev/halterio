/**
 * The Halterio bot (src/bot/, docs/design/halterio-bot.md §11.3, §11.5)
 * against real BotIndex / CloudAccount / device-room DOs, real computer
 * Workflows, the Boat fake and the Linear + GitHub fakes (bot-fake.ts).
 * The switch is off for this tier's routes, as on every deployment; a
 * request with `x-test-bot-intake: on` turns it on (fixture.ts).
 */
import { SELF, env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { proofMessage } from "../../src/account-devices";
import type { BotTask } from "../../src/bot/bot";
import { hmacSha256Hex } from "../../src/bot/linear";
import { HOOK_WAKES_PER_DAY, ensureHookTables } from "../../src/cloud/hooks";
import { cloudAccountName } from "../../src/cloud/policy";
import { decodeDeviceFrame } from "../../src/device-room";
import type { FakeCall } from "./bot-fake";
import { boatControl, boatState, call, connectBoat, newUser, userBearer, type TestUser } from "./cloud-helpers";

const DAY = 86_400_000;
const ON = { "x-test-bot-intake": "on" };
const CONNECT = "https://app.halterio.com/settings/integrations";
const rand = () => crypto.randomUUID().replace(/-/g, "").slice(0, 10);

interface TaskView {
  id: string;
  source: string;
  conversation: string;
  kind: string;
  state: string;
  computer: string;
  outcome?: string;
  sessionUrl?: string;
  pullRequestUrl?: string;
}

// ── fakes ──────────────────────────────────────────────────────────────────

const fakeCalls = async (host: "linear.test" | "github.test"): Promise<FakeCall[]> =>
  ((await (await fetch(`https://${host}/__calls`)).json()) as { calls: FakeCall[] }).calls;

interface Gql {
  query: string;
  variables: Record<string, unknown>;
}
/** Linear GraphQL calls of one operation, for one agent session. */
const linearOps = async (op: "HalterioActivity" | "HalterioSession", session: string) =>
  (await fakeCalls("linear.test"))
    .filter((c) => c.path === "/graphql" && (c.body as Gql).query.includes(op))
    .map((c) => (c.body as Gql).variables)
    .filter((v) => (op === "HalterioActivity" ? (v.input as { agentSessionId: string }).agentSessionId : v.id) === session);

const activities = async (session: string) =>
  (await linearOps("HalterioActivity", session)).map((v) => (v.input as { content: Record<string, string> }).content);

const githubCalls = async (repo: string) => (await fakeCalls("github.test")).filter((c) => c.path.startsWith(`/repos/${repo}/`));

// ── accounts and computers (as in hooks.workerd.test.ts) ───────────────────

/** A person with a running Cloud computer. */
const withComputer = async (u: TestUser) => {
  await connectBoat(u);
  const added = await call("POST", `/cloud/${u.orgId}/computers`, userBearer(u), {});
  expect(added.status, await added.clone().text()).toBe(200);
  const { id } = (await added.json()) as { id: string };
  let sandboxId = "";
  await expect
    .poll(
      async () => {
        const listed = (await (await call("GET", `/cloud/${u.orgId}/computers`, userBearer(u))).json()) as {
          computers: { id: string; state: string; sandbox?: { id: string } }[];
        };
        const c = listed.computers.find((x) => x.id === id);
        sandboxId = c?.sandbox?.id ?? "";
        return c?.state;
      },
      { timeout: 15_000, interval: 50 }
    )
    .toBe("ready");
  return { id, sandboxId };
};

const account = (u: TestUser) => env.CLOUD_ACCOUNTS!.get(env.CLOUD_ACCOUNTS!.idFromName(cloudAccountName(u.orgId, u.userId)));

type Account = { acct: { nextBotAt?: number }; alarm(): Promise<void> };

/** Run the account's alarm now, as when a hand-over is due. */
const alarmNow = (u: TestUser, sql = "UPDATE bot_tasks SET next_at = 0 WHERE state = 'waiting'") =>
  runInDurableObject(account(u), async (instance, state) => {
    const self = instance as unknown as Account;
    self.acct.nextBotAt = 0;
    state.storage.sql.exec(sql);
    await self.alarm();
  });

const tasks = async (u: TestUser) => {
  const r = await call("GET", "/bot/tasks", userBearer(u), undefined, ON);
  expect(r.status, await r.clone().text()).toBe(200);
  return ((await r.json()) as { tasks: TaskView[] }).tasks;
};

/** The task file the computer was handed (its base64 pieces, decoded). */
const handedTask = async (sandboxId: string, taskId: string) => {
  const commands = (await boatState()).calls
    .filter((c) => c.sandboxId === sandboxId && c.path.endsWith("/commands"))
    .map((c) => String((c.body as { command?: unknown } | undefined)?.command ?? ""))
    .filter((c) => c.includes(`halterio-task-${taskId}"`));
  const first = commands.findIndex((c) => c.includes("halterio bot deliver --task-file"));
  expect(first).toBeGreaterThanOrEqual(0);
  const pieces = commands
    .slice(0, first + 1)
    .map((c) => /printf %s '([A-Za-z0-9+/=]*)'/.exec(c)?.[1] ?? "")
    .join("");
  const bytes = Uint8Array.from(atob(pieces), (ch) => ch.charCodeAt(0));
  return { task: JSON.parse(new TextDecoder().decode(bytes)) as BotTask, delivers: commands.filter((c) => c.includes("halterio bot deliver")).length };
};

// ── Linear ─────────────────────────────────────────────────────────────────

/** Install the app in a fresh Linear workspace and link `u` as Linear user `luser`. */
const linkLinear = async (u: TestUser, org = `lorg${rand()}`, luser = `lu${rand()}`) => {
  const install = await call("GET", "/bot/linear/install", userBearer(u), undefined, ON);
  expect(install.status, await install.clone().text()).toBe(200);
  const appUrl = new URL(((await install.json()) as { url: string }).url);
  expect(appUrl.searchParams.get("actor")).toBe("app");
  const first = await SELF.fetch(`https://edge.test/bot/linear/callback?state=${appUrl.searchParams.get("state")}&code=app:${org}`, {
    headers: ON,
    redirect: "manual"
  });
  expect(first.status, await first.clone().text()).toBe(302);
  const linkUrl = new URL(first.headers.get("location")!);
  expect(linkUrl.searchParams.get("actor")).toBeNull();
  const second = await SELF.fetch(`https://edge.test/bot/linear/callback?state=${linkUrl.searchParams.get("state")}&code=user:${org}:${luser}`, {
    headers: ON
  });
  expect(second.status, await second.clone().text()).toBe(200);
  expect(await second.text()).toContain("Linear is connected");
  // The app's token is kept sealed for that workspace.
  await runInDurableObject(env.BOT_INDEX!.get(env.BOT_INDEX!.idFromName("bot1")), (_i, state) => {
    const row = [...state.storage.sql.exec("SELECT envelope FROM linear_installs WHERE organization_id = ?", org)][0];
    expect(String(row?.envelope)).toMatch(/^sealed\./);
    expect(String(row?.envelope)).not.toContain(`lin_app_${org}`);
  });
  return { org, luser };
};

const linearEvent = (org: string, session: string, sender: string, over: Record<string, unknown> = {}) => ({
  type: "AgentSessionEvent",
  action: "created",
  organizationId: org,
  webhookId: "wh-1",
  webhookTimestamp: Date.now(),
  agentSession: {
    id: session,
    creatorId: sender,
    creator: { id: sender, name: "Ada" },
    issue: { id: "iss-1", identifier: "DAN-7", title: "Fix the flaky login test", url: "https://linear.app/acme/issue/DAN-7", team: { key: "DAN", name: "Halterio" } },
    comment: { id: "cmt-1", body: "@Halterio fix this" }
  },
  ...over
});

const sendLinear = async (payload: unknown, opts: { secret?: string; delivery?: string; on?: boolean } = {}) => {
  const body = JSON.stringify(payload);
  const signature = await hmacSha256Hex(opts.secret ?? "lin-webhook-secret", new TextEncoder().encode(body));
  return SELF.fetch("https://edge.test/bot/linear/webhook", {
    method: "POST",
    headers: {
      ...(opts.on === false ? {} : ON),
      "content-type": "application/json",
      "linear-signature": signature,
      "linear-delivery": opts.delivery ?? crypto.randomUUID()
    },
    body
  });
};

const postEvent = (taskId: string, token: string, event: Record<string, unknown>) =>
  call("POST", `/bot/tasks/${taskId}/events`, `Bearer ${token}`, event, ON);

// ── GitHub ─────────────────────────────────────────────────────────────────

const githubComment = (repo: string, senderId: number, over: Record<string, unknown> = {}) => ({
  action: "created",
  installation: { id: 42 },
  repository: { full_name: repo, html_url: `https://github.com/${repo}` },
  issue: { number: 7, title: "Flaky login", body: "It flakes", html_url: `https://github.com/${repo}/issues/7` },
  sender: { id: senderId, login: "ada", type: "User" },
  comment: {
    id: 555,
    body: "@halterio-test please fix",
    author_association: "MEMBER",
    user: { id: senderId, login: "ada", type: "User" },
    html_url: `https://github.com/${repo}/issues/7#issuecomment-555`
  },
  ...over
});

const sendGithub = async (payload: unknown, delivery = crypto.randomUUID(), event = "issue_comment") => {
  const body = JSON.stringify(payload);
  const signature = `sha256=${await hmacSha256Hex("gh-webhook-secret", new TextEncoder().encode(body))}`;
  return SELF.fetch("https://edge.test/bot/github/webhook", {
    method: "POST",
    headers: { ...ON, "content-type": "application/json", "x-hub-signature-256": signature, "x-github-event": event, "x-github-delivery": delivery },
    body
  });
};

const linkGithub = async (u: TestUser) => {
  const r = await call("POST", "/bot/links/github", userBearer(u), undefined, ON);
  expect(r.status, await r.clone().text()).toBe(200);
  return ((await r.json()) as { github: { id: number; login: string } }).github;
};

// ── tests ──────────────────────────────────────────────────────────────────

describe("the switch", () => {
  it("every /bot route answers 404 when BOT_INTAKE is off", async () => {
    const u = newUser("bot");
    const off = [
      await sendLinear(linearEvent("o", "s", "x"), { on: false }),
      await SELF.fetch("https://edge.test/bot/github/webhook", { method: "POST", body: "{}" }),
      await SELF.fetch("https://edge.test/bot/linear/callback?state=x&code=y"),
      await call("POST", `/bot/tasks/tsk_${"0".repeat(32)}/events`, `Bearer ${"a".repeat(43)}`, { seq: 0, type: "started" }),
      await call("POST", `/bot/tasks/tsk_${"0".repeat(32)}/ack`, userBearer(u), { verdict: "Accepted" }),
      await call("GET", "/bot/settings", userBearer(u)),
      await call("GET", "/bot/tasks", userBearer(u)),
      await call("GET", "/bot/linear/install", userBearer(u)),
      await call("DELETE", "/bot/links/linear", userBearer(u))
    ];
    expect(off.map((r) => r.status)).toEqual(off.map(() => 404));
    // On, the same settings route answers.
    expect((await call("GET", "/bot/settings", userBearer(u), undefined, ON)).status).toBe(200);
  });

  it("refuses a webhook with a bad signature or an old timestamp", async () => {
    expect((await sendLinear(linearEvent("o", "s", "x"), { secret: "wrong" })).status).toBe(401);
    expect((await sendLinear(linearEvent("o", "s", "x", { webhookTimestamp: Date.now() - 61_000 }))).status).toBe(401);
    const bad = await SELF.fetch("https://edge.test/bot/github/webhook", {
      method: "POST",
      headers: { ...ON, "x-hub-signature-256": "sha256=00", "x-github-event": "issue_comment" },
      body: "{}"
    });
    expect(bad.status).toBe(401);
  });
});

describe("Linear", () => {
  it("created → a thought, a task, the hand-over to the Cloud computer, then events back", async () => {
    const u = newUser("bot");
    const { sandboxId } = await withComputer(u);
    const { org, luser } = await linkLinear(u);
    const settings = (await (await call("GET", "/bot/settings", userBearer(u), undefined, ON)).json()) as {
      target: string;
      linear: { workspaces: { id: string; installed: boolean }[] };
    };
    expect(settings.target).toBe("cloud");
    expect(settings.linear.workspaces).toEqual([{ id: org, name: `Workspace ${org}`, installed: true }]);

    const session = `ses-${rand()}`;
    const delivery = crypto.randomUUID();
    const sent = await sendLinear(linearEvent(org, session, luser), { delivery });
    expect(sent.status).toBe(200);
    await expect.poll(() => activities(session), { timeout: 10_000 }).toContainEqual({ type: "thought", body: "Sending it to your Cloud computer…" });
    await expect.poll(async () => (await tasks(u)).length, { timeout: 10_000 }).toBe(1);
    // The same delivery again makes nothing new.
    expect((await sendLinear(linearEvent(org, session, luser), { delivery })).status).toBe(200);

    await expect
      .poll(
        async () => {
          await alarmNow(u);
          return (await tasks(u))[0]?.state;
        },
        { timeout: 10_000 }
      )
      .toBe("delivered");
    const [view] = await tasks(u);
    expect(view).toMatchObject({ source: "linear", conversation: `linear:${session}`, kind: "new", computer: "cloud" });
    expect(await tasks(u)).toHaveLength(1);

    const { task, delivers } = await handedTask(sandboxId, view!.id);
    expect(delivers).toBe(1);
    expect(task).toMatchObject({ v: 1, taskId: view!.id, source: "linear", kind: "new", request: "@Halterio fix this", sender: { name: "Ada" } });
    expect(task.context[0]).toMatchObject({ label: "Issue DAN-7" });
    expect(task.context[0]!.text).toContain("Fix the flaky login test");
    expect(task.context.map((c) => c.text)).toContain("Seen on CI too.");
    // The prompting comment is the request, not context.
    expect(task.context.map((c) => c.text)).not.toContain("@Halterio fix this");
    expect(task.hints.names).toEqual(["Halterio", "DAN"]);
    expect(task.reply.url).toBe(`https://edge.test/bot/tasks/${view!.id}/events`);
    expect(task.reply.token).toMatch(/^[A-Za-z0-9_-]{43}$/);

    // Events back: started (with the session link), a duplicate, finished (with a PR), then the token is dead.
    const token = task.reply.token;
    const started = await postEvent(view!.id, token, { seq: 1, type: "started", chatId: "chat-1", sessionUrl: "https://app.halterio.com/s/chat-1" });
    expect(started.status, await started.clone().text()).toBe(200);
    expect(await started.json()).toEqual({ duplicate: false });
    expect(await activities(session)).toContainEqual({ type: "action", action: "Started a session", parameter: "your Cloud computer" });
    expect((await linearOps("HalterioSession", session)).at(-1)).toMatchObject({
      input: { externalUrls: [{ label: "Open in Halterio", url: "https://app.halterio.com/s/chat-1" }] }
    });
    expect(await (await postEvent(view!.id, token, { seq: 1, type: "started" })).json()).toEqual({ duplicate: true });
    expect((await postEvent(view!.id, "x".repeat(43), { seq: 2, type: "progress", text: "hm" })).status).toBe(401);

    const finished = await postEvent(view!.id, token, { seq: 2, type: "finished", text: "Fixed the race.", pullRequestUrl: "https://github.com/acme/app/pull/3" });
    expect(finished.status).toBe(200);
    const response = (await activities(session)).at(-1)!;
    expect(response.type).toBe("response");
    expect(response.body).toContain("Fixed the race.");
    expect(response.body).toContain("https://github.com/acme/app/pull/3");
    expect((await linearOps("HalterioSession", session)).at(-1)).toMatchObject({
      input: {
        externalUrls: [
          { label: "Open in Halterio", url: "https://app.halterio.com/s/chat-1" },
          { label: "Pull request", url: "https://github.com/acme/app/pull/3" }
        ]
      }
    });
    expect((await tasks(u))[0]).toMatchObject({ state: "finished", pullRequestUrl: "https://github.com/acme/app/pull/3" });
    expect((await postEvent(view!.id, token, { seq: 3, type: "progress" })).status).toBe(401);

    // A prompt in the same session: a follow-up to the same computer.
    const prompted = linearEvent(org, session, luser, { action: "prompted", agentActivity: { userId: luser, content: { type: "prompt", body: "also the docs" } } });
    expect((await sendLinear(prompted)).status).toBe(200);
    await expect.poll(async () => (await tasks(u)).length, { timeout: 10_000 }).toBe(2);
    expect((await tasks(u))[0]).toMatchObject({ kind: "followUp", conversation: `linear:${session}` });
  });

  it("an unlinked sender gets an error activity with the connect link", async () => {
    const u = newUser("bot");
    const { org } = await linkLinear(u);
    const session = `ses-${rand()}`;
    expect((await sendLinear(linearEvent(org, session, "stranger"))).status).toBe(200);
    await expect.poll(async () => (await activities(session)).map((a) => a.type), { timeout: 10_000 }).toEqual(["error"]);
    expect((await activities(session))[0]!.body).toContain(CONNECT);
    expect(await tasks(u)).toEqual([]);
  });

  it("no Cloud computer and no home computer: an error activity, no task", async () => {
    const u = newUser("bot");
    const { org, luser } = await linkLinear(u);
    const session = `ses-${rand()}`;
    expect((await sendLinear(linearEvent(org, session, luser))).status).toBe(200);
    await expect.poll(async () => (await activities(session)).map((a) => a.type), { timeout: 10_000 }).toEqual(["error"]);
    expect((await activities(session))[0]!.body).toContain("no Cloud computer");
  });

  it("a computer that refuses the task: failed, and said in the thread", async () => {
    const u = newUser("bot");
    const { sandboxId } = await withComputer(u);
    const { org, luser } = await linkLinear(u);
    await boatControl("__set", { sandboxId, botDeliver: { exitCode: 1, stdout: "Refused: no repository matches this task\n" } });
    const session = `ses-${rand()}`;
    expect((await sendLinear(linearEvent(org, session, luser))).status).toBe(200);
    await expect.poll(async () => (await tasks(u)).length, { timeout: 10_000 }).toBe(1);
    await expect
      .poll(
        async () => {
          await alarmNow(u);
          return (await tasks(u))[0]?.state;
        },
        { timeout: 10_000 }
      )
      .toBe("failed");
    expect((await tasks(u))[0]!.outcome).toBe("no repository matches this task");
    await expect.poll(async () => (await activities(session)).at(-1), { timeout: 10_000 }).toMatchObject({ type: "error" });
    expect((await activities(session)).at(-1)!.body).toContain("no repository matches this task");
  });

  it("starts a stopped Cloud computer, however often it was started today", async () => {
    const u = newUser("bot");
    const { id, sandboxId } = await withComputer(u);
    const { org, luser } = await linkLinear(u);
    expect((await call("POST", `/cloud/${u.orgId}/computers/${id}/stop`, userBearer(u))).status).toBe(200);
    const state = async () => {
      const r = await call("GET", `/cloud/${u.orgId}/computers`, userBearer(u));
      return ((await r.json()) as { computers: { state: string }[] }).computers[0]?.state;
    };
    await expect.poll(state, { timeout: 15_000 }).toBe("stopped");
    const wakes = () =>
      runInDurableObject(account(u), (_i, s) => [...s.storage.sql.exec("SELECT COUNT(*) AS n FROM hook_wakes")][0]!.n);
    // Outside calls used up their day's starts: a task doesn't share them.
    await runInDurableObject(account(u), (_i, s) => {
      ensureHookTables(s.storage.sql);
      for (let i = 0; i < HOOK_WAKES_PER_DAY; i++) s.storage.sql.exec("INSERT INTO hook_wakes (at) VALUES (?)", Date.now() - i * 60_000);
    });
    const session = `ses-${rand()}`;
    expect((await sendLinear(linearEvent(org, session, luser))).status).toBe(200);
    await expect.poll(state, { timeout: 15_000 }).toBe("ready");
    await expect
      .poll(
        async () => {
          await alarmNow(u);
          return (await tasks(u))[0]?.state;
        },
        { timeout: 10_000 }
      )
      .toBe("delivered");
    expect((await handedTask(sandboxId, (await tasks(u))[0]!.id)).task.conversation).toBe(`linear:${session}`);
    expect(await wakes()).toBe(HOOK_WAKES_PER_DAY);
  });

  it("unlinking drops the person's link", async () => {
    const u = newUser("bot");
    const { org, luser } = await linkLinear(u);
    expect(await (await call("DELETE", "/bot/links/linear", userBearer(u), undefined, ON)).json()).toEqual({ removed: 1 });
    const session = `ses-${rand()}`;
    expect((await sendLinear(linearEvent(org, session, luser))).status).toBe(200);
    await expect.poll(async () => (await activities(session)).map((a) => a.type), { timeout: 10_000 }).toEqual(["error"]);
  });
});

describe("GitHub", () => {
  it("a mention → 👀, a task, the hand-over, then one comment made and edited", async () => {
    const u = newUser("bot");
    const { sandboxId } = await withComputer(u);
    const { id: githubId } = await linkGithub(u);
    const repo = `acme/app-${rand()}`;
    const delivery = crypto.randomUUID();
    expect((await sendGithub(githubComment(repo, githubId), delivery)).status).toBe(200);
    await expect
      .poll(async () => (await githubCalls(repo)).map((c) => `${c.method} ${c.path}`), { timeout: 10_000 })
      .toContain(`POST /repos/${repo}/issues/comments/555/reactions`);
    expect((await githubCalls(repo)).find((c) => c.path.endsWith("/reactions"))).toMatchObject({ body: { content: "eyes" }, authorization: "Bearer ghs_reply_42" });
    await expect.poll(async () => (await tasks(u)).length, { timeout: 10_000 }).toBe(1);
    // The same delivery again: nothing new (one reaction, one task).
    expect((await sendGithub(githubComment(repo, githubId), delivery)).status).toBe(200);

    await expect
      .poll(
        async () => {
          await alarmNow(u);
          return (await tasks(u))[0]?.state;
        },
        { timeout: 10_000 }
      )
      .toBe("delivered");
    expect(await tasks(u)).toHaveLength(1);
    expect((await githubCalls(repo)).filter((c) => c.path.endsWith("/reactions"))).toHaveLength(1);
    const [view] = await tasks(u);
    expect(view).toMatchObject({ source: "github", conversation: `github:${repo}#7` });
    const { task } = await handedTask(sandboxId, view!.id);
    expect(task).toMatchObject({ source: "github", request: "@halterio-test please fix", repository: { fullName: repo }, sender: { handle: "ada" } });
    expect(task.context.map((c) => c.text)).toContain("Seen it on main as well.");

    const token = task.reply.token;
    expect((await postEvent(view!.id, token, { seq: 0, type: "started", sessionUrl: "https://app.halterio.com/s/c" })).status).toBe(200);
    const made = (await githubCalls(repo)).filter((c) => c.method === "POST" && c.path === `/repos/${repo}/issues/7/comments`);
    expect(made).toHaveLength(1);
    expect((made[0]!.body as { body: string }).body).toMatch(/^@ada I'm on it, on your Cloud computer\./);
    expect((await postEvent(view!.id, token, { seq: 1, type: "progress", text: "reading" })).status).toBe(200);
    expect((await postEvent(view!.id, token, { seq: 2, type: "finished", text: "Fixed." })).status).toBe(200);
    const edits = (await githubCalls(repo)).filter((c) => c.method === "PATCH");
    expect(edits).toHaveLength(1);
    expect(edits[0]!.path).toMatch(new RegExp(`^/repos/${repo}/issues/comments/\\d+$`));
    expect((edits[0]!.body as { body: string }).body).toContain("Done.");
    // Still one comment made: progress doesn't write, finished edits.
    expect((await githubCalls(repo)).filter((c) => c.method === "POST" && c.path.endsWith("/7/comments"))).toHaveLength(1);
  });

  it("an unlinked sender gets one comment; bots and outsiders are ignored", async () => {
    const repo = `acme/app-${rand()}`;
    expect((await sendGithub(githubComment(repo, 987_654_321))).status).toBe(200);
    await expect
      .poll(async () => (await githubCalls(repo)).filter((c) => c.method === "POST" && c.path.endsWith("/issues/7/comments")).length, { timeout: 10_000 })
      .toBe(1);
    const said = (await githubCalls(repo)).find((c) => c.path.endsWith("/issues/7/comments"))!;
    expect((said.body as { body: string }).body).toContain(CONNECT);

    const outsider = githubComment(repo, 1, { comment: { ...githubComment(repo, 1).comment, author_association: "NONE" } });
    expect(await (await sendGithub(outsider)).json()).toEqual({ received: true, ignored: true });
    const bot = githubComment(repo, 1, { sender: { id: 1, login: "dependabot[bot]", type: "Bot" } });
    expect(await (await sendGithub(bot)).json()).toEqual({ received: true, ignored: true });
    const noMention = githubComment(repo, 1, { comment: { ...githubComment(repo, 1).comment, body: "no mention here" } });
    expect(await (await sendGithub(noMention)).json()).toEqual({ received: true, ignored: true });
  });
});

// ── a home computer ────────────────────────────────────────────────────────

const b64url = (bytes: ArrayBuffer | Uint8Array): string => {
  const raw = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let text = "";
  for (const b of raw) text += String.fromCharCode(b);
  return btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};

/** Publish a computer in the person's account directory (as account-devices.workerd.test.ts). */
const publishComputer = async (u: TestUser, deviceId: string) => {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
  const device = {
    deviceId,
    kind: "computer" as const,
    publicKey: b64url(crypto.getRandomValues(new Uint8Array(32))),
    signingKey: b64url((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer)
  };
  const proof = b64url(await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, new TextEncoder().encode(proofMessage(u.userId, device))));
  const r = await call("POST", "/account/devices", userBearer(u), { ...device, name: "Studio Mac", platform: "macos", addresses: [], proof });
  expect(r.status, await r.clone().text()).toBe(200);
};

describe("a home computer", () => {
  it("a botTasks frame, pending, ack; then the fall-back when it never takes one", async () => {
    const u = newUser("bot");
    const deviceId = `mac-${rand()}`;
    await publishComputer(u, deviceId);
    expect((await call("PUT", "/bot/settings", userBearer(u), { target: "nope" }, ON)).status).toBe(400);
    const set = await call("PUT", "/bot/settings", userBearer(u), { target: deviceId }, ON);
    expect(set.status, await set.clone().text()).toBe(200);

    // The engine is connected to its device room.
    const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(`d2/${deviceId}`));
    const ws = (await room.fetch("https://test/ws?role=host", { headers: { "x-halterio-auth-user": u.userId, upgrade: "websocket" } })).webSocket!;
    ws.accept();
    ws.binaryType = "arraybuffer";
    const kinds: string[] = [];
    ws.addEventListener("message", (e) => {
      kinds.push(decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer)).header.k);
    });

    const { org, luser } = await linkLinear(u);
    const session = `ses-${rand()}`;
    expect((await sendLinear(linearEvent(org, session, luser))).status).toBe(200);
    await expect.poll(() => activities(session), { timeout: 10_000 }).toContainEqual({ type: "thought", body: "Sending it to Studio Mac…" });
    await expect.poll(() => kinds, { timeout: 10_000 }).toContain("botTasks");

    expect((await call("GET", "/bot/tasks/pending?device=other", userBearer(u), undefined, ON)).status).toBe(403);
    const pending = (await (await call("GET", `/bot/tasks/pending?device=${deviceId}`, userBearer(u), undefined, ON)).json()) as { tasks: BotTask[] };
    expect(pending.tasks).toHaveLength(1);
    const task = pending.tasks[0]!;
    expect(task).toMatchObject({ source: "linear", request: "@Halterio fix this" });
    expect((await tasks(u))[0]).toMatchObject({ computer: deviceId, state: "waiting" });

    // Another person's bearer can't ack it; the reply token can.
    expect((await call("POST", `/bot/tasks/${task.taskId}/ack`, userBearer(newUser("bot")), { verdict: "Accepted" }, ON)).status).toBe(401);
    expect((await call("POST", `/bot/tasks/${task.taskId}/ack`, `Bearer ${task.reply.token}`, { verdict: "maybe" }, ON)).status).toBe(400);
    const acked = await call("POST", `/bot/tasks/${task.taskId}/ack`, `Bearer ${task.reply.token}`, { verdict: "Accepted" }, ON);
    expect(acked.status, await acked.clone().text()).toBe(200);
    expect(await acked.json()).toEqual({ state: "delivered" });
    expect(((await (await call("GET", `/bot/tasks/pending?device=${deviceId}`, userBearer(u), undefined, ON)).json()) as { tasks: unknown[] }).tasks).toEqual([]);

    // A second task the computer never takes: an hour on, with no Cloud
    // computer to fall back to, it fails and says so in the thread.
    const later = `ses-${rand()}`;
    expect((await sendLinear(linearEvent(org, later, luser))).status).toBe(200);
    await expect.poll(async () => (await tasks(u)).length, { timeout: 10_000 }).toBe(2);
    await alarmNow(u, `UPDATE bot_tasks SET created_at = created_at - ${2 * 3_600_000} WHERE state = 'waiting'`);
    expect((await tasks(u)).find((t) => t.conversation === `linear:${later}`)).toMatchObject({ state: "failed" });
    await expect.poll(async () => (await activities(later)).at(-1)?.type, { timeout: 10_000 }).toBe("error");
    ws.close();
  });

  it("falls back to the Cloud computer after an hour", async () => {
    const u = newUser("bot");
    const { sandboxId } = await withComputer(u);
    const deviceId = `mac-${rand()}`;
    await publishComputer(u, deviceId);
    expect((await call("PUT", "/bot/settings", userBearer(u), { target: deviceId }, ON)).status).toBe(200);
    const { id: githubId } = await linkGithub(u);
    const repo = `acme/app-${rand()}`;
    expect((await sendGithub(githubComment(repo, githubId))).status).toBe(200);
    await expect.poll(async () => (await tasks(u))[0]?.computer, { timeout: 10_000 }).toBe(deviceId);
    const [view] = await tasks(u);
    await alarmNow(u, `UPDATE bot_tasks SET created_at = created_at - ${2 * 3_600_000} WHERE state = 'waiting'`);
    await expect
      .poll(
        async () => {
          await alarmNow(u);
          return (await tasks(u))[0];
        },
        { timeout: 10_000 }
      )
      .toMatchObject({ state: "delivered", computer: "cloud" });
    expect((await handedTask(sandboxId, view!.id)).task.taskId).toBe(view!.id);
  });
});
