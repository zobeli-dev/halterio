/**
 * HTTP surface of the Halterio bot (docs/design/halterio-bot.md §11.3,
 * §11.5). Every route answers 404 unless `BOT_INTAKE` is `on`.
 *
 * Before the bearer gate:
 *   POST /bot/linear/webhook        Linear-signed AgentSessionEvent (200 at once; the work follows)
 *   POST /bot/github/webhook        GitHub-signed issue_comment / pull_request_review_comment
 *   GET  /bot/linear/callback       Linear OAuth: the app install, then the person's own link
 *   POST /bot/tasks/{id}/events     reply-token bearer: a computer's event {seq, type, …}
 *   POST /bot/tasks/{id}/ack        reply token (bearer or `token`) or the account bearer: {verdict}
 *
 * With the account bearer (a person's, as /account/devices):
 *   GET    /bot/linear/install[?step=link]  → {url}: Linear's consent page
 *   GET    /bot/settings                    target, Linear and GitHub links, the intake switch
 *   PUT    /bot/settings                    {target: "cloud" | <account device id>}
 *   GET    /bot/tasks                       the last 50 tasks
 *   GET    /bot/tasks/pending?device=       a home computer's waiting tasks
 *   POST   /bot/links/github                link the GitHub user of the vault's GitHub sign-in
 *   DELETE /bot/links/{linear|github}       unlink
 */
import { authenticate, bearerFromRequest, type Verified } from "../auth";
import { directoryEntry } from "../account-route";
import type { Env } from "../env";
import { json, jsonError, readBody, readJsonBody } from "../http";
import { cloudAccountName } from "../cloud/policy";
import {
  MAX_EVENT_BODY,
  MAX_WEBHOOK_BODY,
  REPLY_TOKEN_RE,
  TASK_ID_RE,
  botOn,
  connectUrl,
  newTaskId,
  parseBotEvent,
  type TaskInput
} from "./bot";
import type { BotResult } from "./bot-book";
import { botIndexStub, type BotOwner, type OAuthStep } from "./bot-index";
import { githubContext, githubConversation, mentionNames, parseGithubComment, verifyGithubSignature, type GithubIntake } from "./github";
import {
  LINEAR_API,
  LinearApi,
  authorizeUrl,
  exchangeCode,
  freshTimestamp,
  linearContext,
  linearHints,
  parseAgentSessionEvent,
  revokeToken,
  verifyLinearSignature,
  type AgentSessionEvent
} from "./linear";
import { githubApiFor, linearApiFor } from "./replies";

const notFound = () => jsonError(404, "not_found", "Not found.");
const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

type Ctx = Pick<ExecutionContext, "waitUntil"> | undefined;

const accountStub = (env: Env, owner: BotOwner) => {
  const ns = env.CLOUD_ACCOUNTS;
  return ns ? ns.get(ns.idFromName(cloudAccountName(owner.orgId, owner.userId))) : undefined;
};

const reply = <T>(result: BotResult<T>, map: (value: T) => Response = (v) => json(v)): Response =>
  result.ok ? map(result.value) : jsonError(result.status, result.error, result.message);

const edgeUrlOf = (env: Env, url: URL): string => (env.CLOUD_EDGE_URL ?? url.origin).replace(/\/+$/, "");

const parseJson = (bytes: Uint8Array): unknown => {
  try {
    return JSON.parse(new TextDecoder().decode(bytes)) as unknown;
  } catch {
    return undefined;
  }
};

/** Background work: after the answer when the runtime lets us, else now. */
const later = async (ctx: Ctx, work: Promise<void>): Promise<void> => {
  const guarded = work.catch((e) => console.error("bot: background work failed", String(e)));
  if (ctx) ctx.waitUntil(guarded);
  else await guarded;
};

const escapeHtml = (text: string): string =>
  text.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);

/** The page the OAuth flow ends on. */
const page = (title: string, text: string, status = 200): Response =>
  new Response(
    `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">` +
      `<title>${escapeHtml(title)}</title><style>body{font:16px/1.5 system-ui,sans-serif;max-width:32rem;margin:4rem auto;padding:0 1rem}</style>` +
      `</head><body><h1>${escapeHtml(title)}</h1><p>${escapeHtml(text)}</p></body></html>`,
    { status, headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store", "referrer-policy": "no-referrer" } }
  );

// ── before the bearer gate ─────────────────────────────────────────────────

/** `/bot/*` routes that carry no account bearer; every `/bot/*` path when
 * the switch is off (404). Undefined for anything else. */
export const handleBotPublicRoute = async (request: Request, env: Env, url: URL, ctx?: Ctx): Promise<Response | undefined> => {
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "bot") return undefined;
  if (!botOn(env)) return notFound();
  const path = parts.slice(1).join("/");
  try {
    if (path === "linear/webhook") return request.method === "POST" ? await linearWebhook(request, env, url, ctx) : jsonError(405, "method_not_allowed", "POST only.");
    if (path === "github/webhook") return request.method === "POST" ? await githubWebhook(request, env, url, ctx) : jsonError(405, "method_not_allowed", "POST only.");
    if (path === "linear/callback") return request.method === "GET" ? await linearCallback(env, url) : jsonError(405, "method_not_allowed", "GET only.");
    if (parts[1] === "tasks" && parts.length === 4 && TASK_ID_RE.test(parts[2]!) && (parts[3] === "events" || parts[3] === "ack")) {
      if (request.method !== "POST") return jsonError(405, "method_not_allowed", "POST only.");
      return parts[3] === "events" ? await taskEvent(request, env, parts[2]!) : await taskAck(request, env, parts[2]!);
    }
  } catch (e) {
    console.error("bot route failed", path, String(e));
    return jsonError(503, "unavailable", "Try again.");
  }
  return undefined;
};

async function linearWebhook(request: Request, env: Env, url: URL, ctx: Ctx): Promise<Response> {
  const body = await readBody(request, MAX_WEBHOOK_BODY);
  if (!body) return jsonError(413, "too_large", "Body too large.");
  if (!(await verifyLinearSignature(env.LINEAR_BOT_WEBHOOK_SECRET, body, request.headers.get("linear-signature")))) {
    return jsonError(401, "bad_signature", "Signature doesn't match.");
  }
  const payload = parseJson(body);
  if (!freshTimestamp(payload, Date.now())) return jsonError(401, "stale", "webhookTimestamp is too old.");
  const event = parseAgentSessionEvent(payload);
  if (!event) return json({ received: true, ignored: true });
  const record = payload as Record<string, unknown>;
  const delivery =
    request.headers.get("linear-delivery")?.trim().slice(0, 128) ||
    `${event.agentSessionId}:${String(record.webhookId ?? "")}:${String(record.webhookTimestamp ?? "")}`;
  await later(ctx, linearTask(env, event, delivery, edgeUrlOf(env, url)));
  return json({ received: true });
}

/** A Linear agent session event → a thought within 10 s, then a task (or
 * an `error` activity saying why not). */
async function linearTask(env: Env, event: AgentSessionEvent, delivery: string, edgeUrl: string): Promise<void> {
  const index = botIndexStub(env);
  if (!index || !(await index.claimDelivery("linear", delivery))) return;
  // Stop: the session in Halterio is the person's to stop (v1).
  if (event.stop) return;
  const api = await linearApiFor(env, event.organizationId);
  if (!api) {
    console.warn("bot: a Linear event for a workspace without the app", event.organizationId);
    return;
  }
  const session = event.agentSessionId;
  const error = async (body: string) => {
    const r = await api.createActivity(session, { type: "error", body });
    if (!r.ok) console.warn("bot: Linear error activity failed", r.reason);
  };
  const owner = event.senderId ? await index.linearOwner(event.organizationId, event.senderId) : undefined;
  if (!owner) return error(`Connect your Linear account to Halterio first, then try again: ${connectUrl(env)}`);
  const stub = accountStub(env, owner);
  if (!stub) return error("Halterio can't take tasks on this server.");
  const conversation = `linear:${session}`;
  const prepared = await stub.botPrepare(owner, conversation);
  if (!prepared.ok) return error(prepared.message);
  const thought = await api.createActivity(session, { type: "thought", body: prepared.value.label });
  if (!thought.ok) console.warn("bot: Linear thought failed", thought.reason);

  let issue = event.issue;
  let comments: { id?: string; body: string; author?: string }[] = [...event.previousComments];
  let request: string;
  let context: TaskInput["context"] = [];
  if (event.action === "created") {
    if (issue?.id) {
      const read = await api.issueContext(issue.id);
      if (read.ok) {
        issue = read.value;
        comments = [...read.value.comments];
      } else console.warn("bot: Linear issue read failed", read.reason);
    }
    request =
      event.commentBody ??
      (issue?.title ? `Work on ${issue.identifier ? `${issue.identifier}: ` : ""}${issue.title}` : "Work on this issue.");
    context = linearContext(issue, comments, event.commentId, event.guidance);
  } else {
    request = event.promptBody ?? "";
    if (!request.trim()) return;
  }
  const taskId = newTaskId();
  await index.bindTask(taskId, owner);
  const input: TaskInput = {
    source: "linear",
    conversation,
    kind: event.action === "created" ? "new" : "followUp",
    title: [issue?.identifier, issue?.title].filter(Boolean).join(" ") || "Linear task",
    sender: { name: event.senderName ?? "A Linear user" },
    request,
    context,
    hints: { names: linearHints(issue), repositories: [] },
    links: issue?.url ? { thread: issue.url } : {},
    reply: { source: "linear", organizationId: event.organizationId, agentSessionId: session }
  };
  const taken = await stub.botIntake(owner, taskId, input, edgeUrl);
  if (!taken.ok) await error(taken.message);
}

async function githubWebhook(request: Request, env: Env, url: URL, ctx: Ctx): Promise<Response> {
  const body = await readBody(request, MAX_WEBHOOK_BODY);
  if (!body) return jsonError(413, "too_large", "Body too large.");
  if (!(await verifyGithubSignature(env.GITHUB_APP_WEBHOOK_SECRET, body, request.headers.get("x-hub-signature-256")))) {
    return jsonError(401, "bad_signature", "Signature doesn't match.");
  }
  const eventName = request.headers.get("x-github-event");
  if (eventName === "ping") return json({ received: true });
  const intake = parseGithubComment(eventName, parseJson(body), mentionNames(env.GITHUB_APP_SLUG));
  if (intake.kind === "ignore") return json({ received: true, ignored: true });
  const delivery = request.headers.get("x-github-delivery")?.trim().slice(0, 128) || `${intake.repository.fullName}:${intake.commentId}`;
  await later(ctx, githubTask(env, intake, delivery, edgeUrlOf(env, url)));
  return json({ received: true });
}

/** A mention → 👀, then a task (or one comment saying why not). */
async function githubTask(env: Env, intake: Extract<GithubIntake, { kind: "task" }>, delivery: string, edgeUrl: string): Promise<void> {
  const index = botIndexStub(env);
  if (!index || !(await index.claimDelivery("github", delivery))) return;
  const repo = intake.repository.fullName;
  const api = await githubApiFor(env, intake.installationId, repo);
  if (!api) return;
  const eyes = await api.react(intake.commentId, intake.event === "pull_request_review_comment");
  if (!eyes.ok) console.warn("bot: GitHub reaction failed", eyes.reason);
  const login = intake.sender.login;
  const say = async (text: string) => {
    const r = await api.comment(intake.number, `@${login} ${text}`);
    if (!r.ok) console.warn("bot: GitHub comment failed", r.reason);
  };
  const owner = await index.githubOwner(intake.sender.id);
  if (!owner) return say(`link your GitHub account to Halterio first, then mention me again: ${connectUrl(env)}`);
  const stub = accountStub(env, owner);
  if (!stub) return say("Halterio can't take tasks on this server.");
  const listed = await api.comments(intake.number);
  if (!listed.ok) console.warn("bot: GitHub comments read failed", listed.reason);
  const taskId = newTaskId();
  await index.bindTask(taskId, owner);
  const input: TaskInput = {
    source: "github",
    conversation: githubConversation(repo, intake.number),
    kind: "new",
    title: `${repo}#${intake.number}${intake.title ? ` ${intake.title}` : ""}`,
    sender: { name: login, handle: login },
    request: intake.commentBody,
    context: githubContext(intake, listed.ok ? listed.value : []),
    repository: intake.repository,
    hints: { names: [repo.slice(repo.indexOf("/") + 1)], repositories: [{ fullName: repo, confidence: 1 }] },
    links: { thread: intake.commentUrl ?? intake.threadUrl ?? `${intake.repository.url}/issues/${intake.number}` },
    reply: { source: "github", repository: repo, number: intake.number, installationId: intake.installationId, mention: login }
  };
  const taken = await stub.botIntake(owner, taskId, input, edgeUrl);
  if (!taken.ok) await say(taken.message);
}

async function linearCallback(env: Env, url: URL): Promise<Response> {
  const index = botIndexStub(env);
  const clientId = env.LINEAR_BOT_CLIENT_ID;
  const clientSecret = env.LINEAR_BOT_CLIENT_SECRET;
  if (!index || !clientId || !clientSecret) return page("Linear isn't set up", "Linear can't be connected on this server.", 503);
  const owner = await index.takeState(url.searchParams.get("state") ?? "");
  if (!owner) return page("This link has expired", "Start again from Settings → Integrations in Halterio.", 400);
  if (url.searchParams.get("error")) return page("Linear wasn't connected", "Linear didn't give Halterio access. You can try again from Settings → Integrations.", 400);
  const code = url.searchParams.get("code");
  if (!code) return page("Linear wasn't connected", "Linear's answer had no code. Try again from Settings → Integrations.", 400);
  const api = env.BOT_LINEAR_API_URL ?? LINEAR_API;
  const redirectUri = `${edgeUrlOf(env, url)}/bot/linear/callback`;
  const fetchFn = (input: string, init?: RequestInit) => fetch(input, init);
  const exchanged = await exchangeCode({ api, clientId, clientSecret, code, redirectUri }, fetchFn);
  if (exchanged.kind !== "ok") {
    console.warn("bot: Linear code exchange failed", exchanged.kind, exchanged.reason);
    return page("Linear wasn't connected", "Linear refused the sign-in. Try again from Settings → Integrations.", 502);
  }
  const viewer = await new LinearApi(exchanged.tokens.accessToken, fetchFn, api).viewer();
  if (!viewer.ok || !viewer.value.organization) {
    return page("Linear wasn't connected", "Halterio couldn't read your Linear workspace. Try again from Settings → Integrations.", 502);
  }
  const organization = viewer.value.organization;
  const who = { orgId: owner.orgId, userId: owner.userId };
  if (owner.step === "app") {
    await index.saveLinearInstall(organization, viewer.value.id, exchanged.tokens, who);
    // Then the person's own Linear identity, for the link.
    const state = await index.newState(who, "link");
    return Response.redirect(authorizeUrl({ clientId, redirectUri, state, app: false }), 302);
  }
  await index.linkLinear(
    {
      organizationId: organization.id,
      ...(organization.name ? { organizationName: organization.name } : {}),
      userId: viewer.value.id,
      ...(viewer.value.name ? { userName: viewer.value.name } : {})
    },
    who
  );
  await revokeToken(api, exchanged.tokens.accessToken, fetchFn);
  const installed = await index.linearInstalled(organization.id);
  return page(
    "Linear is connected",
    installed
      ? `Delegate an issue to Halterio, or mention @Halterio in ${organization.name ?? "your workspace"}. You can close this tab.`
      : `You're linked, but Halterio isn't installed in ${organization.name ?? "this workspace"} yet: a workspace admin adds it from Settings → Integrations.`
  );
}

async function taskEvent(request: Request, env: Env, taskId: string): Promise<Response> {
  const token = bearerFromRequest(request);
  if (!token || !REPLY_TOKEN_RE.test(token)) return jsonError(401, "bad_token", "A task's reply token is required.");
  const owner = await botIndexStub(env)?.taskOwner(taskId);
  const stub = owner && accountStub(env, owner);
  if (!stub) return jsonError(401, "bad_token", "That token isn't this task's.");
  const event = parseBotEvent(await readJsonBody(request, MAX_EVENT_BODY));
  if (!event) return jsonError(400, "bad_event", "Expected {seq, type, text?, chatId?, sessionUrl?, pullRequestUrl?}.");
  return reply(await stub.botEvent(taskId, token, event));
}

async function taskAck(request: Request, env: Env, taskId: string): Promise<Response> {
  const body = (await readJsonBody(request, 4096)) as { verdict?: unknown; token?: unknown } | undefined;
  const verdict = typeof body?.verdict === "string" ? body.verdict : "";
  const owner = await botIndexStub(env)?.taskOwner(taskId);
  const stub = owner && accountStub(env, owner);
  if (!owner || !stub) return notFound();
  const bearer = bearerFromRequest(request);
  const token = bearer && REPLY_TOKEN_RE.test(bearer) ? bearer : typeof body?.token === "string" ? body.token : undefined;
  if (token !== undefined && REPLY_TOKEN_RE.test(token)) {
    const r = await stub.botAck(taskId, token, verdict);
    if (r.ok || r.error !== "bad_token") return reply(r);
  }
  // The account's own bearer vouches for its engine as well.
  const auth = await authenticate(env, request);
  if (auth?.kind !== "user" || auth.userId !== owner.userId || auth.orgId !== owner.orgId) {
    return jsonError(401, "bad_token", "The task's reply token or your account's sign-in is required.");
  }
  return reply(await stub.botAck(taskId, undefined, verdict));
}

// ── with the account bearer ────────────────────────────────────────────────

/** `/bot/*` routes for the person's apps and engines (account bearer).
 * Undefined for any other path. */
export const handleBotRoute = async (request: Request, env: Env, auth: Verified, url: URL): Promise<Response | undefined> => {
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "bot") return undefined;
  if (!botOn(env)) return notFound();
  if (auth.kind !== "user") return jsonError(403, "forbidden", "Only a person's sign-in reaches the bot's settings.");
  if (!auth.orgId) return jsonError(400, "no_org", "Sign in to a Halterio workspace first.");
  const owner: BotOwner = { orgId: auth.orgId, userId: auth.userId };
  const index = botIndexStub(env);
  const stub = accountStub(env, owner);
  if (!index || !stub) return jsonError(503, "unavailable", "The Halterio bot isn't available on this server.");
  const path = parts.slice(1).join("/");
  try {
    if (path === "linear/install") {
      if (request.method !== "GET") return jsonError(405, "method_not_allowed", "GET only.");
      const clientId = env.LINEAR_BOT_CLIENT_ID;
      if (!clientId || !env.LINEAR_BOT_CLIENT_SECRET) return jsonError(503, "unavailable", "Linear can't be connected on this server.");
      const step: OAuthStep = url.searchParams.get("step") === "link" ? "link" : "app";
      const state = await index.newState(owner, step);
      return json({ url: authorizeUrl({ clientId, redirectUri: `${edgeUrlOf(env, url)}/bot/linear/callback`, state, app: step === "app" }) });
    }
    if (path === "settings") {
      if (request.method === "GET") return await settings(env, auth, owner, url);
      if (request.method === "PUT") {
        const body = (await readJsonBody(request, 4096)) as { target?: unknown } | undefined;
        const target = body?.target;
        if (target !== "cloud") {
          if (typeof target !== "string" || !ID_RE.test(target)) return jsonError(400, "bad_target", "target is `cloud` or one of your computers.");
          const entry = await directoryEntry(env, auth.userId, target);
          if (!entry || entry.revokedAt !== undefined || entry.kind !== "computer") {
            return jsonError(400, "bad_target", "That isn't one of your computers.");
          }
        }
        return reply(await stub.botSetTarget(owner, target as string));
      }
      return jsonError(405, "method_not_allowed", "GET or PUT.");
    }
    if (path === "tasks") return request.method === "GET" ? reply(await stub.botTasks(owner)) : jsonError(405, "method_not_allowed", "GET only.");
    if (path === "tasks/pending") {
      if (request.method !== "GET") return jsonError(405, "method_not_allowed", "GET only.");
      const device = url.searchParams.get("device") ?? "";
      const entry = ID_RE.test(device) ? await directoryEntry(env, auth.userId, device) : undefined;
      if (!entry || entry.revokedAt !== undefined) return jsonError(403, "not_in_directory", "That computer isn't on your account.");
      return reply(await stub.botPending(owner, device));
    }
    if (path === "links/github" && request.method === "POST") {
      const vault = env.VAULT;
      if (!vault) return jsonError(503, "unavailable", "GitHub can't be linked on this server.");
      const identity = await vault.githubIdentity({ userId: auth.userId, orgId: auth.orgId, kind: "user" });
      if (!identity.ok) {
        const message = identity.error === "not_found" ? "Sign in to GitHub in Halterio first." : identity.message;
        return jsonError(identity.status === 200 ? 502 : identity.status, identity.error, message);
      }
      await index.linkGithub(identity.value.id, identity.value.login, owner);
      return json({ github: { id: identity.value.id, login: identity.value.login } });
    }
    if (parts[1] === "links" && parts.length === 3 && (parts[2] === "linear" || parts[2] === "github")) {
      if (request.method !== "DELETE") return jsonError(405, "method_not_allowed", "DELETE only.");
      return json({ removed: await index.unlink(parts[2], owner) });
    }
  } catch (e) {
    console.error("bot route failed", path, String(e));
    return jsonError(503, "unavailable", "The Halterio bot is temporarily unavailable; try again.");
  }
  return notFound();
};

async function settings(env: Env, auth: Verified, owner: BotOwner, url: URL): Promise<Response> {
  const stub = accountStub(env, owner)!;
  const index = botIndexStub(env)!;
  const [current, links] = await Promise.all([stub.botSettings(owner), index.links(owner)]);
  if (!current.ok) return reply(current);
  let githubInstallUrl: string | undefined;
  try {
    const status = await env.VAULT?.status({ userId: auth.userId, orgId: owner.orgId, kind: "user" });
    if (status?.ok) githubInstallUrl = status.value.githubInstallUrl;
  } catch {
    // Best effort: the install link only.
  }
  return json({
    intake: true,
    target: current.value.target,
    linear: {
      available: Boolean(env.LINEAR_BOT_CLIENT_ID && env.LINEAR_BOT_CLIENT_SECRET),
      installUrl: `${edgeUrlOf(env, url)}/bot/linear/install`,
      workspaces: links.linear.map((l) => ({ id: l.organizationId, name: l.organizationName, installed: l.installed })),
      links: links.linear
    },
    github: {
      linked: links.github ?? null,
      ...(githubInstallUrl ? { installUrl: githubInstallUrl } : {})
    },
    connectUrl: connectUrl(env)
  });
}
