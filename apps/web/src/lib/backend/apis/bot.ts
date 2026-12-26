// The Halterio bot as the signed-in account sees it (docs/design/halterio-bot.md §11.5
// "Routes for the apps", §11.6): Settings → Integrations' calls.
//
// Every call goes to the edge's `/bot/*` through the app server's allowlisted proxy
// (/api/edge/*) with the account's sign-in, not through an engine. The desktop app asks
// its engine (`BotAccountSettings` and the rest), which calls the same routes.
//
// The edge answers every `/bot/*` route with 404 while the bot is switched off
// (`BOT_INTAKE`): `settings()` then resolves null ("Not available yet"), never an error.

import { field } from "../live/edge";

/** `target` when tasks go to the account's Cloud computer (the default). */
export const CLOUD_TARGET = "cloud";

export interface BotLinearLink {
  organizationId: string;
  organizationName?: string;
  userId: string;
  userName?: string;
  /** The Halterio app is installed in that workspace: delegating works. */
  installed: boolean;
}

export interface BotSettings {
  /** `cloud` or the account device id that takes tasks. */
  target: string;
  linear: {
    /** The server can connect Linear at all. */
    available: boolean;
    links: BotLinearLink[];
  };
  github: {
    linked?: { id: number; login: string };
    /** The Halterio GitHub App's install page. */
    installUrl?: string;
  };
}

export type BotTaskState = "waiting" | "delivered" | "running" | "asking" | "finished" | "failed" | "other";

export interface BotTask {
  id: string;
  source: "linear" | "github";
  title: string;
  state: BotTaskState;
  /** `cloud` or the account device id. */
  computer: string;
  createdAt: number;
  updatedAt: number;
  chatId?: string;
  pullRequestUrl?: string;
  /** Why it failed, or how it ended. */
  outcome?: string;
  threadUrl?: string;
}

/** What Link GitHub found. */
export type GithubLinkResult = { kind: "linked"; login: string } | { kind: "needsGithubSignIn" };

export interface BotApi {
  /** HTTP: `GET /bot/settings`. Null when the bot is off on Halterio's servers. */
  settings(): Promise<BotSettings | null>;
  /** HTTP: `GET /bot/tasks`: the last 50, newest first. None when the bot is off. */
  tasks(): Promise<BotTask[]>;
  /** HTTP: `PUT /bot/settings {target}`. */
  setTarget(target: string): Promise<void>;
  /** HTTP: `GET /bot/linear/install` → Linear's consent page (only ever linear.app). */
  linearInstallUrl(): Promise<string>;
  /** HTTP: `POST /bot/links/github`: link the GitHub user of Halterio's GitHub sign-in. */
  linkGithub(): Promise<GithubLinkResult>;
  /** HTTP: `DELETE /bot/links/{source}`. */
  unlink(source: "linear" | "github"): Promise<void>;
}

/** The lowercase verb phrases errors are built from ("Couldn’t …"). */
export const BOT_ACTION = {
  settings: "load Integrations",
  tasks: "load your recent tasks",
  target: "change where tasks run",
  linear: "connect Linear",
  github: "link GitHub",
  unlinkLinear: "disconnect Linear",
  unlinkGithub: "unlink GitHub",
} as const;

/** The edge's sentence for a GitHub link with no GitHub sign-in in Halterio. */
export const GITHUB_SIGN_IN_FIRST = "Sign in to GitHub in Halterio first.";

const str = (v: unknown): string | undefined => (typeof v === "string" && v !== "" ? v : undefined);
const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

/** `GET /bot/settings` as the page reads it. */
export function parseSettings(body: unknown): BotSettings {
  const linear = field(body, "linear");
  const github = field(body, "github");
  const linked = field(github, "linked");
  const login = str(field(linked, "login"));
  const installUrl = str(field(github, "installUrl"));
  return {
    target: str(field(body, "target")) ?? CLOUD_TARGET,
    linear: {
      available: field(linear, "available") === true,
      links: arr(field(linear, "links")).flatMap((l) => {
        const organizationId = str(field(l, "organizationId"));
        const userId = str(field(l, "userId"));
        if (!organizationId || !userId) return [];
        const organizationName = str(field(l, "organizationName"));
        const userName = str(field(l, "userName"));
        return [{ organizationId, userId, installed: field(l, "installed") === true, ...(organizationName ? { organizationName } : {}), ...(userName ? { userName } : {}) }];
      }),
    },
    github: {
      ...(login ? { linked: { id: num(field(linked, "id")), login } } : {}),
      ...(installUrl?.startsWith("https://") ? { installUrl } : {}),
    },
  };
}

const STATES = new Set<BotTaskState>(["waiting", "delivered", "running", "asking", "finished", "failed"]);

/** `GET /bot/tasks` as the page reads it; rows it can't read are dropped. */
export function parseTasks(body: unknown): BotTask[] {
  return arr(field(body, "tasks")).flatMap((t) => {
    const id = str(field(t, "id"));
    const source = field(t, "source");
    if (!id || (source !== "linear" && source !== "github")) return [];
    const state = str(field(t, "state")) as BotTaskState | undefined;
    const chatId = str(field(t, "chatId"));
    const pullRequestUrl = str(field(t, "pullRequestUrl"));
    const outcome = str(field(t, "outcome"));
    const threadUrl = str(field(t, "threadUrl"));
    return [
      {
        id,
        source,
        title: str(field(t, "title")) ?? "",
        state: state && STATES.has(state) ? state : "other",
        computer: str(field(t, "computer")) ?? CLOUD_TARGET,
        createdAt: num(field(t, "createdAt")),
        updatedAt: num(field(t, "updatedAt")),
        ...(chatId ? { chatId } : {}),
        ...(pullRequestUrl?.startsWith("https://") ? { pullRequestUrl } : {}),
        ...(outcome ? { outcome } : {}),
        ...(threadUrl?.startsWith("https://") ? { threadUrl } : {}),
      },
    ];
  });
}

/** Only Linear's own consent page is ever opened. */
export function isLinearUrl(value: unknown): value is string {
  if (typeof value !== "string") return false;
  try {
    const url = new URL(value);
    return url.protocol === "https:" && (url.hostname === "linear.app" || url.hostname.endsWith(".linear.app"));
  } catch {
    return false;
  }
}
