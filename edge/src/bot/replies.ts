/**
 * Writing in the thread a task came from (docs/design/halterio-bot.md
 * §11.5): Linear activities with the workspace's app token (BotIndex), and
 * the bot's one GitHub comment with an installation token the vault mints
 * for that repository. Used by the routes (the first thought, refusals) and
 * by CloudAccount (a computer's events, delivery failures).
 */
import type { Env } from "../env";
import type { BotEvent, ReplyTarget } from "./bot";
import { botIndexStub } from "./bot-index";
import { GITHUB_API, GithubApi, githubCommentText } from "./github";
import { LINEAR_API, LinearApi, linearActivity } from "./linear";

type ReplyEnv = Pick<Env, "BOT_INDEX" | "VAULT" | "BOT_LINEAR_API_URL" | "BOT_GITHUB_API_URL">;

/** The workspace's Linear API, when the app is installed there. */
export const linearApiFor = async (env: ReplyEnv, organizationId: string): Promise<LinearApi | undefined> => {
  const token = await botIndexStub(env)?.linearToken(organizationId);
  return token ? new LinearApi(token, (input, init) => fetch(input, init), env.BOT_LINEAR_API_URL ?? LINEAR_API) : undefined;
};

/** Installation tokens, per isolate, while they have more than this left. */
const TOKEN_REUSE_MS = 5 * 60_000;
const githubTokens = new Map<string, { token: string; expiresAt: number }>();

/** GitHub's API for one repository, as the App in `installationId`. */
export const githubApiFor = async (env: ReplyEnv, installationId: number, repository: string): Promise<GithubApi | undefined> => {
  const key = `${installationId}:${repository.toLowerCase()}`;
  const cached = githubTokens.get(key);
  let token = cached && cached.expiresAt - Date.now() > TOKEN_REUSE_MS ? cached.token : undefined;
  if (!token) {
    const minted = await env.VAULT?.botGithubToken(installationId, repository);
    if (!minted?.ok) {
      console.warn("bot: no GitHub reply token", installationId, minted?.error ?? "no vault");
      return undefined;
    }
    token = minted.value.token;
    githubTokens.set(key, minted.value);
  }
  return new GithubApi(token, repository, (input, init) => fetch(input, init), env.BOT_GITHUB_API_URL ?? GITHUB_API);
};

/** What became of writing in the thread. `retry`: worth trying again.
 * `reply`: the target with the comment the bot made. */
export interface Written {
  readonly ok: boolean;
  readonly retry: boolean;
  readonly reply: ReplyTarget;
}

/**
 * Write `event` in the task's thread. `links`: the session's links as they
 * now stand (Linear replaces the whole list), set when `linksChanged`.
 */
export const writeEvent = async (
  env: ReplyEnv,
  reply: ReplyTarget,
  event: BotEvent,
  computer: string,
  linksChanged: boolean
): Promise<Written> => {
  if (reply.source === "linear") {
    const api = await linearApiFor(env, reply.organizationId);
    if (!api) return { ok: false, retry: false, reply };
    const { content, externalUrls } = linearActivity(event, computer);
    const r = await api.createActivity(reply.agentSessionId, content);
    if (!r.ok) {
      console.warn("bot: Linear activity failed", r.reason);
      return { ok: false, retry: !r.unauthorized, reply };
    }
    if (linksChanged && externalUrls) {
      const links = await api.setExternalUrls(reply.agentSessionId, externalUrls);
      if (!links.ok) console.warn("bot: Linear session links failed", links.reason);
    }
    return { ok: true, retry: false, reply };
  }
  const text = githubCommentText(event, reply.mention, computer);
  if (text === undefined) return { ok: true, retry: false, reply };
  const api = await githubApiFor(env, reply.installationId, reply.repository);
  if (!api) return { ok: false, retry: true, reply };
  if (reply.commentId !== undefined) {
    const edited = await api.editComment(reply.commentId, text);
    if (edited.ok) return { ok: true, retry: false, reply };
    // Deleted by someone: write a new one.
    if (edited.status !== 404) return { ok: false, retry: edited.status === 0 || edited.status >= 500, reply };
  }
  const made = await api.comment(reply.number, text);
  if (!made.ok) return { ok: false, retry: made.status === 0 || made.status >= 500, reply };
  return { ok: true, retry: false, reply: { ...reply, commentId: made.value } };
};

/** A refusal or failure in the thread, before or without a computer. */
export const writeFailure = (env: ReplyEnv, reply: ReplyTarget, text: string): Promise<Written> =>
  writeEvent(env, reply, { seq: 0, type: "failed", text }, "", false);
