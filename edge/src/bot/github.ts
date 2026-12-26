/**
 * GitHub for the Halterio bot (docs/design/halterio-bot.md §5.6, §11.5):
 * `@halterio` in an issue or pull request comment, through the existing
 * Halterio GitHub App. Its webhook (`POST /bot/github/webhook`) is signed
 * with `GITHUB_APP_WEBHOOK_SECRET`; replies (an 👀 reaction, then one
 * comment edited per event) use an installation token the vault mints for
 * that one repository (vault `botGithubToken`).
 */
import type { BotEvent, ContextItem } from "./bot";
import { GITHUB_CONTEXT_COMMENTS, cutChars } from "./bot";
import { hmacSha256Hex, type FetchFn } from "./linear";

export const GITHUB_API = "https://api.github.com";
/** Authors whose mention starts a task (the PR triggers' filter). */
export const TRUSTED_ASSOCIATIONS: ReadonlySet<string> = new Set(["OWNER", "MEMBER", "COLLABORATOR"]);
const UPSTREAM_TIMEOUT_MS = 8_000;
const REPO_RE = /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})\/[A-Za-z0-9._-]{1,100}$/;

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const str = (value: unknown): string | undefined => (typeof value === "string" && value !== "" ? value : undefined);
const int = (value: unknown): number | undefined =>
  typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : undefined;

/** `X-Hub-Signature-256: sha256=<hex>` over the raw body. */
export const verifyGithubSignature = async (secret: string | undefined, body: Uint8Array, header: string | null): Promise<boolean> => {
  const match = header?.trim().match(/^sha256=([0-9a-fA-F]{64})$/);
  if (!secret || !match) return false;
  const expected = await hmacSha256Hex(secret, body);
  const given = match[1]!.toLowerCase();
  let diff = 0;
  for (let i = 0; i < expected.length; i++) diff |= expected.charCodeAt(i) ^ given.charCodeAt(i);
  return diff === 0;
};

/** The names that summon the bot: `halterio` and the App's slug. */
export const mentionNames = (slug: string | undefined): string[] => {
  const names = new Set(["halterio"]);
  if (slug && /^[A-Za-z0-9-]{1,100}$/.test(slug)) names.add(slug.toLowerCase());
  return [...names];
};

const escape = (s: string): string => s.replace(/[.*+?^${}()|[\]\\-]/g, "\\$&");

/** Strip what GitHub doesn't render as a mention: fenced and inline code
 * and quoted lines. */
const prose = (body: string): string =>
  body
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/`[^`\n]*`/g, " ")
    .split("\n")
    .filter((line) => !line.trimStart().startsWith(">"))
    .join("\n");

/** Whether `body` mentions one of `names` (`@halterio`, `@halterio[bot]`),
 * outside code and quotes, as a whole handle (not `@halterio-dev`, not an
 * e-mail address). */
export const mentionsBot = (body: string, names: readonly string[]): boolean => {
  if (names.length === 0) return false;
  const re = new RegExp(`(^|[^A-Za-z0-9_.@/-])@(?:${names.map(escape).join("|")})(?:\\[bot\\])?(?![A-Za-z0-9_-])`, "i");
  return re.test(prose(body));
};

export type GithubIntake =
  | {
      readonly kind: "task";
      readonly event: "issue_comment" | "pull_request_review_comment";
      readonly installationId: number;
      readonly repository: { readonly fullName: string; readonly url: string };
      readonly number: number;
      readonly isPullRequest: boolean;
      readonly title: string;
      readonly body: string;
      readonly commentId: number;
      readonly commentBody: string;
      readonly commentUrl?: string;
      readonly threadUrl?: string;
      readonly sender: { readonly id: number; readonly login: string };
      /** Review comments: the file and the diff hunk they're on. */
      readonly reviewPath?: string;
      readonly diffHunk?: string;
    }
  | { readonly kind: "ignore"; readonly why: string };

const ignore = (why: string): GithubIntake => ({ kind: "ignore", why });

/**
 * A comment that should become a task, or why not: only new
 * `issue_comment` and `pull_request_review_comment` comments that mention
 * the bot, by a person (not a bot, not the App), whose association is
 * OWNER, MEMBER or COLLABORATOR.
 */
export const parseGithubComment = (event: string | null, payload: unknown, names: readonly string[]): GithubIntake => {
  if (event !== "issue_comment" && event !== "pull_request_review_comment") return ignore(`event ${event ?? "none"}`);
  if (!isObject(payload)) return ignore("not an object");
  if (payload.action !== "created") return ignore(`action ${String(payload.action)}`);
  const comment = isObject(payload.comment) ? payload.comment : undefined;
  const sender = isObject(payload.sender) ? payload.sender : undefined;
  const repo = isObject(payload.repository) ? payload.repository : undefined;
  const installation = isObject(payload.installation) ? payload.installation : undefined;
  const author = isObject(comment?.user) ? comment!.user : sender;
  if (!comment || !sender || !repo || !author) return ignore("missing fields");
  const login = str(sender.login) ?? "";
  if (sender.type === "Bot" || author.type === "Bot" || login.endsWith("[bot]")) return ignore("a bot");
  if (isObject(comment.performed_via_github_app)) return ignore("an app");
  const association = str(comment.author_association) ?? "";
  if (!TRUSTED_ASSOCIATIONS.has(association)) return ignore(`association ${association || "none"}`);
  const commentBody = str(comment.body) ?? "";
  if (!mentionsBot(commentBody, names)) return ignore("no mention");
  const installationId = int(installation?.id);
  const fullName = str(repo.full_name);
  const senderId = int(sender.id);
  const commentId = int(comment.id);
  if (!installationId || !fullName || !REPO_RE.test(fullName) || !senderId || !commentId) return ignore("missing ids");
  const issue = isObject(payload.issue) ? payload.issue : undefined;
  const pull = isObject(payload.pull_request) ? payload.pull_request : undefined;
  const thread = event === "pull_request_review_comment" ? pull : issue;
  const number = int(thread?.number);
  if (!thread || !number) return ignore("no issue or pull request");
  const isPullRequest = event === "pull_request_review_comment" || isObject(issue?.pull_request);
  return {
    kind: "task",
    event,
    installationId,
    repository: { fullName, url: str(repo.html_url) ?? `https://github.com/${fullName}` },
    number,
    isPullRequest,
    title: str(thread.title) ?? "",
    body: str(thread.body) ?? "",
    commentId,
    commentBody,
    ...(str(comment.html_url) ? { commentUrl: comment.html_url as string } : {}),
    ...(str(thread.html_url) ? { threadUrl: thread.html_url as string } : {}),
    sender: { id: senderId, login },
    ...(str(comment.path) ? { reviewPath: comment.path as string } : {}),
    ...(str(comment.diff_hunk) ? { diffHunk: comment.diff_hunk as string } : {})
  };
};

/** `github:<owner>/<repo>#<number>`. */
export const githubConversation = (fullName: string, number: number): string => `github:${fullName}#${number}`;

/** The context of a GitHub task: the issue or pull request, the review
 * comment's hunk, then the last comments (oldest first) without the
 * prompting one. */
export const githubContext = (
  intake: Extract<GithubIntake, { kind: "task" }>,
  comments: readonly { id: number; body: string; author?: string }[]
): ContextItem[] => {
  const kind = intake.isPullRequest ? "Pull request" : "Issue";
  const items: ContextItem[] = [{ label: `${kind} #${intake.number}`, text: [intake.title ? `# ${intake.title}` : "", intake.body].filter(Boolean).join("\n\n") }];
  if (intake.reviewPath) items.push({ label: `Review comment on ${intake.reviewPath}`, text: intake.diffHunk ?? "" });
  for (const c of comments.filter((c) => c.id !== intake.commentId).slice(-GITHUB_CONTEXT_COMMENTS)) {
    items.push({ label: "Comment", ...(c.author ? { author: c.author } : {}), text: c.body });
  }
  return items;
};

// ── replies ──────────────────────────────────────────────────────────────

export type GithubCall<T> = { readonly ok: true; readonly value: T } | { readonly ok: false; readonly status: number; readonly reason: string };

/** GitHub's REST API with one installation token, in one repository. */
export class GithubApi {
  constructor(
    private readonly token: string,
    private readonly repository: string,
    private readonly fetchFn: FetchFn = (input, init) => fetch(input, init),
    private readonly api: string = GITHUB_API
  ) {}

  private async call(method: string, path: string, body?: unknown): Promise<GithubCall<unknown>> {
    const [owner, name] = this.repository.split("/").map(encodeURIComponent);
    let response: Response;
    try {
      response = await this.fetchFn(`${this.api}/repos/${owner}/${name}${path}`, {
        method,
        headers: {
          accept: "application/vnd.github+json",
          authorization: `Bearer ${this.token}`,
          "user-agent": "halterio-edge",
          "x-github-api-version": "2022-11-28",
          ...(body === undefined ? {} : { "content-type": "application/json" })
        },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
        signal: AbortSignal.timeout(UPSTREAM_TIMEOUT_MS)
      });
    } catch {
      return { ok: false, status: 0, reason: "timeout or network error" };
    }
    if (!response.ok) return { ok: false, status: response.status, reason: `GitHub HTTP ${response.status}` };
    return { ok: true, value: await response.json().catch(() => null) };
  }

  /** 👀 on the comment that asked. */
  async react(commentId: number, review: boolean): Promise<GithubCall<unknown>> {
    return this.call("POST", `/${review ? "pulls" : "issues"}/comments/${commentId}/reactions`, { content: "eyes" });
  }

  async comment(number: number, body: string): Promise<GithubCall<number>> {
    const r = await this.call("POST", `/issues/${number}/comments`, { body });
    if (!r.ok) return r;
    const id = isObject(r.value) ? int(r.value.id) : undefined;
    return id ? { ok: true, value: id } : { ok: false, status: 0, reason: "no comment id" };
  }

  async editComment(commentId: number, body: string): Promise<GithubCall<unknown>> {
    return this.call("PATCH", `/issues/comments/${commentId}`, { body });
  }

  /** The thread's comments (the first 100; the context takes the last 20). */
  async comments(number: number): Promise<GithubCall<{ id: number; body: string; author?: string }[]>> {
    const r = await this.call("GET", `/issues/${number}/comments?per_page=100`);
    if (!r.ok) return r;
    const list = Array.isArray(r.value) ? r.value : [];
    return {
      ok: true,
      value: list
        .filter(isObject)
        .map((c) => ({ id: int(c.id) ?? 0, body: str(c.body) ?? "", ...(isObject(c.user) && str(c.user.login) ? { author: c.user.login as string } : {}) }))
        .filter((c) => c.id > 0 && c.body !== "")
    };
  }
}

/** The bot's one comment in a thread, as it reads after `event` (§11.5:
 * edited for started, question, finished and failed). Undefined: this event
 * doesn't change it (progress). */
export const githubCommentText = (event: BotEvent, mention: string, computer: string): string | undefined => {
  const who = mention ? `@${mention} ` : "";
  const session = event.sessionUrl ? ` [Open the session in Halterio](${event.sessionUrl}).` : "";
  switch (event.type) {
    case "started":
      return `${who}I'm on it, on ${computer}.${session}`;
    case "progress":
      return undefined;
    case "question":
      return `${who}A question before I go on:\n\n${quote(event.text || "(see the session)")}\n\nAnswer in a comment that mentions @halterio.${session}`;
    case "finished": {
      const pr = event.pullRequestUrl ? `\n\nPull request: ${event.pullRequestUrl}` : "";
      return `${who}Done.${session}\n\n${quote(event.text || "No summary.")}${pr}`;
    }
    case "failed":
      return `${who}This didn't work: ${cutChars(event.text || "the task failed", 1000)}${session}`;
  }
};

const quote = (text: string): string =>
  cutChars(text, 4000)
    .split("\n")
    .map((line) => `> ${line}`)
    .join("\n");
