// The bot API over the edge, through the app server's allowlisted proxy (../edge.ts): no
// engine, so Settings → Integrations works with none of the person's computers online.
// A 404 on a read is the bot switched off on Halterio's servers ("Not available yet").

import { BOT_ACTION, GITHUB_SIGN_IN_FIRST, isLinearUrl, parseSettings, parseTasks, type BotApi, type GithubLinkResult } from "../../apis/bot";
import { BackendError } from "../../backend";
import { edgeCall, edgeFailure, field, type EdgeReply } from "../edge";
import type { LiveApiDeps } from "./deps";

const TIMEOUT_MS = 20_000;

/** A mutation refused with the edge's plain 404: the bot is off. */
const NOT_AVAILABLE = "Linear and GitHub tasks aren’t available on Halterio’s servers yet.";

const ok = (reply: EdgeReply) => reply.status >= 200 && reply.status < 300;

function changeFailure(action: string, reply: EdgeReply): BackendError {
  if (reply.status === 404 && field(reply.body, "message") !== GITHUB_SIGN_IN_FIRST) {
    return new BackendError("rejected", action, { detail: NOT_AVAILABLE, raw: `HTTP ${reply.status}` });
  }
  return edgeFailure(action, reply, "other");
}

export function bot(deps: LiveApiDeps): BotApi {
  const { core } = deps;
  const call = (action: string, method: "GET" | "POST" | "PUT" | "DELETE", path: string, body?: unknown) => edgeCall(core, action, method, () => path, body, TIMEOUT_MS);

  return {
    async settings() {
      const reply = await call(BOT_ACTION.settings, "GET", "/bot/settings");
      if (reply.status === 404) return null;
      if (!ok(reply)) throw edgeFailure(BOT_ACTION.settings, reply, "other");
      if (field(reply.body, "intake") === false) return null;
      return parseSettings(reply.body);
    },

    async tasks() {
      const reply = await call(BOT_ACTION.tasks, "GET", "/bot/tasks");
      if (reply.status === 404) return [];
      if (!ok(reply)) throw edgeFailure(BOT_ACTION.tasks, reply, "other");
      return parseTasks(reply.body);
    },

    async setTarget(target) {
      const reply = await call(BOT_ACTION.target, "PUT", "/bot/settings", { target });
      if (!ok(reply)) throw changeFailure(BOT_ACTION.target, reply);
    },

    async linearInstallUrl() {
      const reply = await call(BOT_ACTION.linear, "GET", "/bot/linear/install");
      if (!ok(reply)) throw changeFailure(BOT_ACTION.linear, reply);
      const url = field(reply.body, "url");
      if (!isLinearUrl(url)) throw new BackendError("unknown", BOT_ACTION.linear, { raw: "not a linear.app url" });
      return url;
    },

    async linkGithub(): Promise<GithubLinkResult> {
      const reply = await call(BOT_ACTION.github, "POST", "/bot/links/github", {});
      if (reply.status === 404 && field(reply.body, "message") === GITHUB_SIGN_IN_FIRST) return { kind: "needsGithubSignIn" };
      if (!ok(reply)) throw changeFailure(BOT_ACTION.github, reply);
      const login = field(field(reply.body, "github"), "login");
      if (typeof login !== "string" || login === "") throw new BackendError("unknown", BOT_ACTION.github, { raw: "no login" });
      return { kind: "linked", login };
    },

    async unlink(source) {
      const action = source === "linear" ? BOT_ACTION.unlinkLinear : BOT_ACTION.unlinkGithub;
      const reply = await call(action, "DELETE", `/bot/links/${source}`);
      if (!ok(reply)) throw changeFailure(action, reply);
    },
  };
}
