/**
 * Linear for the Halterio bot (docs/design/halterio-bot.md §5.9, §11.5):
 * a public OAuth app installed with `actor=app`, its `AgentSessionEvent`
 * webhooks, and the GraphQL calls it makes (https://api.linear.app/graphql).
 * Every query string is in `LINEAR_QUERIES`; tests answer them with a fake
 * (test/workerd/bot-fakes.ts).
 *
 * Field names follow Linear's developer docs as read on 2026-12-17
 * (https://linear.app/developers/agents, …/agent-interaction,
 * …/oauth-2-0-authentication, …/webhooks). The docs don't spell out every
 * field of the webhook payload, so `parseAgentSessionEvent` reads the shapes
 * it may arrive in and refuses what it can't place.
 */
import type { BotEvent, ContextItem } from "./bot";
import { cutChars } from "./bot";

export const LINEAR_AUTHORIZE_URL = "https://linear.app/oauth/authorize";
export const LINEAR_API = "https://api.linear.app";

/** The app install's scopes (§11.5) and the person's own link (read only). */
export const APP_SCOPES = "read,write,app:assignable,app:mentionable";
export const LINK_SCOPES = "read";
/** Linear: the webhook's `webhookTimestamp` within a minute of now. */
export const WEBHOOK_TOLERANCE_MS = 60_000;

export type FetchFn = (input: string, init?: RequestInit) => Promise<Response>;
const UPSTREAM_TIMEOUT_MS = 8_000;

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const str = (value: unknown): string | undefined => (typeof value === "string" && value !== "" ? value : undefined);

const hex = (bytes: ArrayBuffer): string => [...new Uint8Array(bytes)].map((b) => b.toString(16).padStart(2, "0")).join("");

/** Constant time over equal-length strings. */
const sameText = (a: string, b: string): boolean => {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
};

export const hmacSha256Hex = async (secret: string, body: Uint8Array): Promise<string> => {
  const key = await crypto.subtle.importKey("raw", new TextEncoder().encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return hex(await crypto.subtle.sign("HMAC", key, body));
};

/** `Linear-Signature`: hex HMAC-SHA256 of the raw body under the webhook's
 * signing secret. */
export const verifyLinearSignature = async (secret: string | undefined, body: Uint8Array, header: string | null): Promise<boolean> => {
  if (!secret || !header || !/^[0-9a-fA-F]{64}$/.test(header.trim())) return false;
  return sameText(await hmacSha256Hex(secret, body), header.trim().toLowerCase());
};

/** `webhookTimestamp` (Unix ms) within a minute of `now`. */
export const freshTimestamp = (payload: unknown, now: number): boolean => {
  const ts = isObject(payload) ? payload.webhookTimestamp : undefined;
  return typeof ts === "number" && Math.abs(now - ts) <= WEBHOOK_TOLERANCE_MS;
};

// ── the AgentSessionEvent webhook ────────────────────────────────────────

export interface LinearIssueRef {
  readonly id: string;
  readonly identifier?: string;
  readonly title?: string;
  readonly description?: string;
  readonly url?: string;
  readonly teamKey?: string;
  readonly teamName?: string;
}

export interface AgentSessionEvent {
  readonly action: "created" | "prompted";
  readonly organizationId: string;
  readonly agentSessionId: string;
  /** The Linear user who delegated, mentioned or wrote the follow-up. */
  readonly senderId?: string;
  readonly senderName?: string;
  readonly issue?: LinearIssueRef;
  /** `created`: the comment that mentioned the app, if one did. */
  readonly commentId?: string;
  readonly commentBody?: string;
  /** `prompted`: the person's new message. */
  readonly promptBody?: string;
  /** `prompted`: a stop signal, not a message. */
  readonly stop?: boolean;
  readonly previousComments: readonly { body: string; author?: string }[];
  readonly guidance?: string;
}

const issueRef = (value: unknown): LinearIssueRef | undefined => {
  if (!isObject(value) || !str(value.id)) return undefined;
  const team = isObject(value.team) ? value.team : undefined;
  return {
    id: value.id as string,
    ...(str(value.identifier) ? { identifier: value.identifier as string } : {}),
    ...(str(value.title) ? { title: value.title as string } : {}),
    ...(str(value.description) ? { description: value.description as string } : {}),
    ...(str(value.url) ? { url: value.url as string } : {}),
    ...(str(team?.key) ? { teamKey: team!.key as string } : {}),
    ...(str(team?.name) ? { teamName: team!.name as string } : {})
  };
};

const nameOf = (user: unknown): string | undefined =>
  isObject(user) ? (str(user.displayName) ?? str(user.name)) : undefined;

/**
 * An `AgentSessionEvent` webhook (`type: "AgentSessionEvent"`), or undefined
 * for any other payload. The sender is the session's creator on `created`
 * (who delegated or mentioned) and the prompt's author on `prompted`.
 */
export const parseAgentSessionEvent = (payload: unknown): AgentSessionEvent | undefined => {
  if (!isObject(payload) || payload.type !== "AgentSessionEvent") return undefined;
  const action = payload.action;
  if (action !== "created" && action !== "prompted") return undefined;
  const session = isObject(payload.agentSession) ? payload.agentSession : undefined;
  const organizationId = str(payload.organizationId) ?? str(session?.organizationId);
  const agentSessionId = str(session?.id);
  if (!session || !organizationId || !agentSessionId) return undefined;
  const comment = isObject(session.comment) ? session.comment : undefined;
  const activity = isObject(payload.agentActivity) ? payload.agentActivity : undefined;
  const content = isObject(activity?.content) ? activity!.content : undefined;
  const creator = isObject(session.creator) ? session.creator : undefined;
  const activityUser = isObject(activity?.user) ? activity!.user : undefined;
  const senderId =
    action === "prompted"
      ? (str(activity?.userId) ?? str(activityUser?.id) ?? str(session.creatorId) ?? str(creator?.id))
      : (str(session.creatorId) ?? str(creator?.id) ?? str(comment?.userId));
  const senderName = action === "prompted" ? (nameOf(activityUser) ?? nameOf(creator)) : nameOf(creator);
  const signal = str(activity?.signal) ?? str(content?.signal);
  const previous = Array.isArray(payload.previousComments) ? payload.previousComments : [];
  const issue = issueRef(session.issue) ?? (str(session.issueId) ? { id: session.issueId as string } : undefined);
  const promptBody = str(content?.body) ?? str(activity?.body);
  return {
    action,
    organizationId,
    agentSessionId,
    ...(senderId ? { senderId } : {}),
    ...(senderName ? { senderName } : {}),
    ...(issue ? { issue } : {}),
    ...(str(comment?.id) ? { commentId: comment!.id as string } : {}),
    ...(str(comment?.body) ? { commentBody: comment!.body as string } : {}),
    ...(action === "prompted" && promptBody ? { promptBody } : {}),
    ...(action === "prompted" && signal === "stop" ? { stop: true } : {}),
    previousComments: previous
      .filter(isObject)
      .map((c) => ({ body: str(c.body) ?? "", ...(nameOf(c.user) ? { author: nameOf(c.user)! } : {}) }))
      .filter((c) => c.body !== ""),
    ...(typeof payload.guidance === "string" && payload.guidance.trim() ? { guidance: payload.guidance } : {})
  };
};

// ── OAuth ────────────────────────────────────────────────────────────────

export interface LinearTokenSet {
  readonly accessToken: string;
  readonly refreshToken?: string;
  /** Unix ms; absent = Linear didn't say. */
  readonly expiresAt?: number;
}

export const authorizeUrl = (opts: { clientId: string; redirectUri: string; state: string; app: boolean }): string => {
  const url = new URL(LINEAR_AUTHORIZE_URL);
  url.searchParams.set("client_id", opts.clientId);
  url.searchParams.set("redirect_uri", opts.redirectUri);
  url.searchParams.set("response_type", "code");
  url.searchParams.set("scope", opts.app ? APP_SCOPES : LINK_SCOPES);
  url.searchParams.set("state", opts.state);
  if (opts.app) url.searchParams.set("actor", "app");
  url.searchParams.set("prompt", "consent");
  return url.href;
};

const timed = async (fetchFn: FetchFn, url: string, init: RequestInit): Promise<Response | undefined> => {
  try {
    return await fetchFn(url, { ...init, signal: AbortSignal.timeout(UPSTREAM_TIMEOUT_MS) });
  } catch {
    return undefined;
  }
};

export type TokenOutcome =
  | { readonly kind: "ok"; readonly tokens: LinearTokenSet }
  /** Linear refused the code or refresh token (`invalid_grant`, 400/401). */
  | { readonly kind: "rejected"; readonly reason: string }
  | { readonly kind: "failed"; readonly reason: string };

const tokenCall = async (api: string, form: Record<string, string>, fetchFn: FetchFn, now: number): Promise<TokenOutcome> => {
  const response = await timed(fetchFn, `${api}/oauth/token`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded", accept: "application/json" },
    body: new URLSearchParams(form).toString()
  });
  if (!response) return { kind: "failed", reason: "timeout or network error" };
  const body: unknown = await response.json().catch(() => undefined);
  if (response.status === 400 || response.status === 401) {
    const error = isObject(body) ? str(body.error) : undefined;
    return { kind: "rejected", reason: error ?? `Linear HTTP ${response.status}` };
  }
  if (!response.ok || !isObject(body) || !str(body.access_token)) return { kind: "failed", reason: `Linear HTTP ${response.status}` };
  const expiresIn = typeof body.expires_in === "number" && body.expires_in > 0 ? body.expires_in : undefined;
  return {
    kind: "ok",
    tokens: {
      accessToken: body.access_token as string,
      ...(str(body.refresh_token) ? { refreshToken: body.refresh_token as string } : {}),
      ...(expiresIn ? { expiresAt: now + expiresIn * 1000 } : {})
    }
  };
};

export const exchangeCode = (
  opts: { api: string; clientId: string; clientSecret: string; code: string; redirectUri: string },
  fetchFn: FetchFn,
  now = Date.now()
): Promise<TokenOutcome> =>
  tokenCall(
    opts.api,
    {
      grant_type: "authorization_code",
      code: opts.code,
      redirect_uri: opts.redirectUri,
      client_id: opts.clientId,
      client_secret: opts.clientSecret
    },
    fetchFn,
    now
  );

export const refreshTokens = (
  opts: { api: string; clientId: string; clientSecret: string; refreshToken: string },
  fetchFn: FetchFn,
  now = Date.now()
): Promise<TokenOutcome> =>
  tokenCall(
    opts.api,
    { grant_type: "refresh_token", refresh_token: opts.refreshToken, client_id: opts.clientId, client_secret: opts.clientSecret },
    fetchFn,
    now
  );

/** Best effort: the person's own `read` token is used once, for `viewer`. */
export const revokeToken = async (api: string, token: string, fetchFn: FetchFn): Promise<void> => {
  await timed(fetchFn, `${api}/oauth/revoke`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ token }).toString()
  });
};

// ── GraphQL ──────────────────────────────────────────────────────────────

/** Every query and mutation the bot sends Linear. */
export const LINEAR_QUERIES = {
  /** The token's user (the app user for an app token) and workspace. */
  viewer: `query HalterioViewer { viewer { id name displayName organization { id name urlKey } } }`,
  /** An issue and its last comments, for a task's context. */
  issueContext: `query HalterioIssue($id: String!) {
  issue(id: $id) {
    id identifier title description url
    team { key name }
    comments(last: 20) { nodes { id body createdAt user { name displayName } } }
  }
}`,
  activityCreate: `mutation HalterioActivity($input: AgentActivityCreateInput!) {
  agentActivityCreate(input: $input) { success }
}`,
  sessionUpdate: `mutation HalterioSession($id: String!, $input: AgentSessionUpdateInput!) {
  agentSessionUpdate(id: $id, input: $input) { success }
}`
} as const;

/** An activity's content (`AgentActivityCreateInput.content`). */
export type ActivityContent =
  | { readonly type: "thought" | "elicitation" | "response" | "error"; readonly body: string }
  | { readonly type: "action"; readonly action: string; readonly parameter: string; readonly result?: string };

export interface ExternalUrl {
  readonly label: string;
  readonly url: string;
}

export type LinearCall<T> =
  | { readonly ok: true; readonly value: T }
  /** 401: the token is dead (the app was uninstalled, or it expired). */
  | { readonly ok: false; readonly unauthorized: boolean; readonly reason: string };

export interface LinearViewer {
  readonly id: string;
  readonly name?: string;
  readonly organization?: { readonly id: string; readonly name?: string; readonly urlKey?: string };
}

export interface LinearIssueContext extends LinearIssueRef {
  readonly comments: readonly { id: string; body: string; author?: string }[];
}

/** Linear's GraphQL API with one token. */
export class LinearApi {
  constructor(
    private readonly token: string,
    private readonly fetchFn: FetchFn = (input, init) => fetch(input, init),
    private readonly api: string = LINEAR_API
  ) {}

  private async gql(query: string, variables: Record<string, unknown>): Promise<LinearCall<Record<string, unknown>>> {
    const response = await timed(this.fetchFn, `${this.api}/graphql`, {
      method: "POST",
      headers: { "content-type": "application/json", authorization: `Bearer ${this.token}` },
      body: JSON.stringify({ query, variables })
    });
    if (!response) return { ok: false, unauthorized: false, reason: "timeout or network error" };
    if (response.status === 401) return { ok: false, unauthorized: true, reason: "Linear HTTP 401" };
    const body: unknown = await response.json().catch(() => undefined);
    if (!response.ok || !isObject(body)) return { ok: false, unauthorized: false, reason: `Linear HTTP ${response.status}` };
    if (Array.isArray(body.errors) && body.errors.length > 0) {
      const first = body.errors[0];
      const code = isObject(first) && isObject(first.extensions) ? str(first.extensions.code) : undefined;
      const message = isObject(first) ? str(first.message) : undefined;
      return { ok: false, unauthorized: code === "AUTHENTICATION_ERROR", reason: cutChars(message ?? "Linear GraphQL error", 200) };
    }
    return isObject(body.data) ? { ok: true, value: body.data } : { ok: false, unauthorized: false, reason: "no data" };
  }

  async viewer(): Promise<LinearCall<LinearViewer>> {
    const r = await this.gql(LINEAR_QUERIES.viewer, {});
    if (!r.ok) return r;
    const v = isObject(r.value.viewer) ? r.value.viewer : undefined;
    if (!v || !str(v.id)) return { ok: false, unauthorized: false, reason: "no viewer" };
    const org = isObject(v.organization) ? v.organization : undefined;
    return {
      ok: true,
      value: {
        id: v.id as string,
        ...(nameOf(v) ? { name: nameOf(v)! } : {}),
        ...(org && str(org.id)
          ? { organization: { id: org.id as string, ...(str(org.name) ? { name: org.name as string } : {}), ...(str(org.urlKey) ? { urlKey: org.urlKey as string } : {}) } }
          : {})
      }
    };
  }

  async issueContext(id: string): Promise<LinearCall<LinearIssueContext>> {
    const r = await this.gql(LINEAR_QUERIES.issueContext, { id });
    if (!r.ok) return r;
    const ref = issueRef(r.value.issue);
    if (!ref) return { ok: false, unauthorized: false, reason: "no issue" };
    const issue = r.value.issue as Record<string, unknown>;
    const nodes = isObject(issue.comments) && Array.isArray(issue.comments.nodes) ? issue.comments.nodes : [];
    return {
      ok: true,
      value: {
        ...ref,
        comments: nodes
          .filter(isObject)
          .map((c) => ({ id: str(c.id) ?? "", body: str(c.body) ?? "", ...(nameOf(c.user) ? { author: nameOf(c.user)! } : {}) }))
          .filter((c) => c.body !== "")
      }
    };
  }

  async createActivity(agentSessionId: string, content: ActivityContent, ephemeral = false): Promise<LinearCall<true>> {
    const r = await this.gql(LINEAR_QUERIES.activityCreate, {
      input: { agentSessionId, content, ...(ephemeral ? { ephemeral: true } : {}) }
    });
    return r.ok ? { ok: true, value: true } : r;
  }

  async setExternalUrls(agentSessionId: string, externalUrls: readonly ExternalUrl[]): Promise<LinearCall<true>> {
    const r = await this.gql(LINEAR_QUERIES.sessionUpdate, { id: agentSessionId, input: { externalUrls } });
    return r.ok ? { ok: true, value: true } : r;
  }
}

// ── tasks from Linear, and events back ───────────────────────────────────

/** The context of a Linear task: the issue, then its comments (oldest first),
 * without the prompting comment, which is the request. */
export const linearContext = (
  issue: LinearIssueRef | undefined,
  comments: readonly { id?: string; body: string; author?: string }[],
  promptingCommentId?: string,
  guidance?: string
): ContextItem[] => {
  const items: ContextItem[] = [];
  if (issue) {
    const label = issue.identifier ? `Issue ${issue.identifier}` : "Issue";
    items.push({ label, text: [issue.title ? `# ${issue.title}` : "", issue.description ?? ""].filter(Boolean).join("\n\n") });
  }
  for (const c of comments) {
    if (promptingCommentId && c.id === promptingCommentId) continue;
    items.push({ label: "Comment", ...(c.author ? { author: c.author } : {}), text: c.body });
  }
  if (guidance) items.push({ label: "Workspace guidance", text: guidance });
  return items;
};

/** Repository and project names the engine may match a Linear issue on. */
export const linearHints = (issue: LinearIssueRef | undefined): string[] =>
  [issue?.teamName, issue?.teamKey].filter((n): n is string => typeof n === "string" && n !== "");

/** What a computer's event becomes in Linear (§11.5): an activity, and the
 * session's links when they change. */
export const linearActivity = (
  event: BotEvent,
  computer: string
): { content: ActivityContent; externalUrls?: ExternalUrl[] } => {
  const links: ExternalUrl[] = [];
  if (event.sessionUrl) links.push({ label: "Open in Halterio", url: event.sessionUrl });
  if (event.pullRequestUrl) links.push({ label: "Pull request", url: event.pullRequestUrl });
  const withLinks = links.length > 0 ? { externalUrls: links } : {};
  switch (event.type) {
    case "started":
      return { content: { type: "action", action: "Started a session", parameter: computer, ...(event.text ? { result: event.text } : {}) }, ...withLinks };
    case "progress":
      return { content: { type: "thought", body: event.text || "Working…" }, ...withLinks };
    case "question":
      return { content: { type: "elicitation", body: event.text || "A question is waiting in Halterio." }, ...withLinks };
    case "finished": {
      const body = [event.text || "Done.", event.pullRequestUrl ? `Pull request: ${event.pullRequestUrl}` : ""].filter(Boolean).join("\n\n");
      return { content: { type: "response", body }, ...withLinks };
    }
    case "failed":
      return { content: { type: "error", body: event.text || "The task failed." }, ...withLinks };
  }
};
