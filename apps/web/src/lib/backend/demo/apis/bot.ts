// The demo's Halterio bot (apis/bot.ts): Linear linked as Dana in Kestrel Labs, GitHub not
// linked yet, tasks on the Cloud computer, and a few recent tasks on the demo's sessions.
// Link GitHub links "dana"; Connect Linear and the App install page stay in the demo (no
// browser trip).
//
// `?demoFail=` kinds:
//   bot   every bot call is refused, as the edge would with a readable reason

import { CLOUD_TARGET, type BotApi, type BotSettings, type BotTask } from "../../apis/bot";
import { BOT_ACTION } from "../../apis/bot";
import { CLOUD, MAC, S } from "../data";
import type { DemoApiDeps } from "./deps";

export function bot(deps: DemoApiDeps): BotApi {
  const settings: BotSettings = {
    target: CLOUD_TARGET,
    linear: { available: true, links: [{ organizationId: "org-kestrel", organizationName: "Kestrel Labs", userId: "u-dana", userName: "Dana", installed: true }] },
    github: { installUrl: "https://github.com/apps/halterio/installations/new" },
  };
  const minutes = (n: number) => deps.t0 - n * 60_000;
  const tasks: BotTask[] = [
    { id: "tsk_demo1", source: "linear", title: "KES-42 Speed up the ingest benchmark", state: "running", computer: CLOUD_TARGET, createdAt: minutes(12), updatedAt: minutes(3), chatId: S.bench },
    { id: "tsk_demo2", source: "github", title: "kestrel/api#118 Audit the auth middleware", state: "finished", computer: CLOUD_TARGET, createdAt: minutes(190), updatedAt: minutes(120), chatId: S.audit, pullRequestUrl: "https://github.com/kestrel/api/pull/121" },
    { id: "tsk_demo3", source: "linear", title: "KES-37 Retry with backoff on 429s", state: "asking", computer: MAC, createdAt: minutes(300), updatedAt: minutes(280), chatId: S.backoff },
    { id: "tsk_demo4", source: "github", title: "kestrel/web#64 Fix the flaky upload test", state: "failed", computer: CLOUD, createdAt: minutes(1500), updatedAt: minutes(1490), outcome: "Your computer is offline" },
  ];
  const copy = (): BotSettings => ({ ...settings, linear: { ...settings.linear, links: [...settings.linear.links] }, github: { ...settings.github } });

  return {
    async settings() {
      deps.check(BOT_ACTION.settings, "bot");
      return deps.later(copy);
    },
    async tasks() {
      deps.check(BOT_ACTION.tasks, "bot");
      return deps.later(() => [...tasks]);
    },
    async setTarget(target) {
      deps.check(BOT_ACTION.target, "bot");
      await deps.later(undefined);
      settings.target = target;
    },
    async linearInstallUrl() {
      deps.check(BOT_ACTION.linear, "bot", "Linear can’t be connected from the demo.");
      return deps.later("https://linear.app/oauth/authorize?demo=1");
    },
    async linkGithub() {
      deps.check(BOT_ACTION.github, "bot");
      await deps.later(undefined);
      settings.github = { ...settings.github, linked: { id: 1, login: "dana" } };
      return { kind: "linked", login: "dana" };
    },
    async unlink(source) {
      deps.check(source === "linear" ? BOT_ACTION.unlinkLinear : BOT_ACTION.unlinkGithub, "bot");
      await deps.later(undefined);
      if (source === "linear") settings.linear.links = [];
      else settings.github = { ...settings.github, linked: undefined };
    },
  };
}
