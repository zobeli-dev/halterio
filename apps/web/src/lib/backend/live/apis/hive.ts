// The Hive over the account relay (../../apis/hive.ts), in the desktop dialog's order
// (crates/ui/src/shell/hive/dialog.rs `create_bug`): an empty session, its name, its row,
// then the kickoff as its first run, so that run already leads (the host adds the lead's
// line to a bug's runs, crates/engine/src/hive.rs).

import { cleanGithubRepos, cleanHue, cleanSpaceIds, kickoffPromptFor, parseHomeFiles, type HiveBug } from "../../../model/hive";
import { withPutOff } from "../../../model/hive-needs";
import { commandProblem, parseOutcome, type HiveOutcome, type OutcomeAction } from "../../../model/hive-outcome";
import { checkOwnTemplate, ownKickoff } from "../../../model/hive-own-templates";
import { keepsOutcomes } from "../../../model/view";
import { EDIT_NOT_EDITABLE, editable } from "../../../model/hive-edit";
import { cleanPurpose } from "../../../model/hive-purpose";
import { browserTz, findTemplate, templateKickoff } from "../../../model/hive-templates";
import { HIVE_ACTION, TIMERS_FRESH_MS, pollingFiles, pollingStore, type BugRowInput, type HiveApi } from "../../apis/hive";
import { hasLookAround, lookAroundAutomation, parseTimersSnapshot, withSaved, type TimersSnapshot } from "../../../model/hive-schedule";
import type { Store } from "../../../store";
import type { Loadable } from "../../backend";
import { BackendError, userError } from "../../errors";
import { createSession } from "../create";
import { uuid } from "../../../protocol/ids";
import type { LiveApiDeps } from "./deps";

const WAKE_TIMEOUT_MS = 120_000;
/** How old an outcome read from its host may get while the Overview shows it. */
const OUTCOME_FRESH_MS = 30_000;

const OUTCOME_ACTION: Record<OutcomeAction["kind"], string> = {
  setGoal: HIVE_ACTION.setGoal,
  addTurns: HIVE_ACTION.addTurns,
  measureNow: HIVE_ACTION.measureNow,
  end: HIVE_ACTION.endOutcome,
};

export function hive({ core, sessions, cloud }: LiveApiDeps): HiveApi {
  const stores = new Map<string, ReturnType<HiveApi["files"]>>();
  // A call that may start a stopped Cloud computer waits for it to connect (session.ts `WAKE_TIMEOUT_MS`;
  // the engine gives a woken computer 90 s, rpc.rs `wake_cloud_host`).
  const wakeOpts = (host: string | undefined) => {
    const d = host !== undefined ? core.deviceView(host) : undefined;
    return d?.isCloud === true && d.presence !== "online" ? { timeoutMs: WAKE_TIMEOUT_MS } : {};
  };
  const timerStores = new Map<string, Store<Loadable<TimersSnapshot>>>();
  const outcomeStores = new Map<string, Store<Loadable<{ outcome: HiveOutcome | null }>>>();

  /** The row's fields, cleaned as the registry keeps them. `purpose` only when the caller sends one ("" clears it). */
  const rowOf = (chatId: string, row: BugRowInput) => {
    const own = core.workspace.get().byId.get(chatId)?.chat.spaceId;
    return {
      species: row.species,
      spaceIds: cleanSpaceIds(row.spaceIds, own),
      githubRepos: cleanGithubRepos(row.githubRepos),
      ...(row.purpose !== undefined ? { purpose: cleanPurpose(row.purpose) ?? "" } : {}),
      ...(row.hue !== undefined ? { hue: row.hue } : {}),
    };
  };

  /** Show the change at once; forget it if the write fails. */
  const optimistic = async (chatId: string, want: HiveBug | null, write: () => Promise<unknown>) => {
    core.localHive.set(chatId, want);
    core.recomputeLocal();
    try {
      await write();
      if (want !== null) {
        core.localHiveReturned.add(want);
        core.recomputeLocal();
      }
    } catch (error) {
      if (core.localHive.get(chatId) === want) core.localHive.delete(chatId);
      core.recomputeLocal();
      throw error;
    }
  };

  const set = (chatId: string, row: BugRowInput, action: string = HIVE_ACTION.change, extra: Record<string, unknown> = {}) => {
    const fields = rowOf(chatId, row);
    const was = core.workspace.get().hive.find((b) => b.sessionId === chatId);
    // What the row will say: its other fields (needs, pause, news) as they are.
    const { purpose: _purpose, hue: _hue, ...kept } = was ?? { purpose: undefined, hue: undefined };
    const purpose = fields.purpose !== undefined ? fields.purpose || undefined : was?.purpose;
    const hue = fields.hue !== undefined ? cleanHue(fields.hue) : was?.hue;
    const want: HiveBug = {
      ...kept,
      sessionId: chatId,
      species: fields.species,
      spaceIds: fields.spaceIds,
      githubRepos: fields.githubRepos,
      createdAt: was?.createdAt ?? core.clock.now(),
      ...(purpose !== undefined ? { purpose } : {}),
      ...(hue !== undefined ? { hue } : {}),
    };
    return optimistic(chatId, want, () => core.mutate(action, { op: "setHiveBug", chatId, ...fields, ...extra }));
  };

  /** The bug's host: `HiveFiles` is answered there (forwarded by the home engine when it is not this link's). */
  const hostOf = (chatId: string) => core.workspace.get().byId.get(chatId)?.deviceId;

  /** One call about the bug's outcome, to its host, which answers with the outcome as it is then: shown at once. */
  const askOutcome = async (chatId: string, action: string, method: string, params: Record<string, unknown>) => {
    const host = hostOf(chatId);
    if (host === undefined) throw new BackendError("notFound", action);
    const reply = await core.hostCall<{ outcome?: unknown } | null>(host, action, method, { chatId, ...params }, wakeOpts(host));
    const outcome = parseOutcome(chatId, reply?.outcome) ?? null;
    core.hiveLocal.outcome(chatId, outcome, core.clock.now());
    core.recomputeLocal();
    outcomeStores.get(chatId)?.set({ status: "ready", data: { outcome } });
  };

  return {
    async create(input) {
      const { name, species, spaceIds, githubRepos, target, config, hue } = input;
      if (target.kind === "none") throw new BackendError("rejected", HIVE_ACTION.create, { detail: "A bug starts in a project." });
      // A new bug sends its purpose only when it has one.
      const purpose = cleanPurpose(input.purpose);
      // H7: a template this build knows; its id and this browser's zone ride on the create's row only.
      const template = findTemplate(input.template);
      // H18: one of the person's own. A host that never sees its row gets the rules in the first message.
      const own = template ? undefined : core.workspace.get().hiveTemplates.find((t) => t.id === input.template);
      const picked = template ?? own;
      const extra = picked ? { template: picked.id, templateTz: browserTz() } : {};
      try {
        return await createSession(
          core,
          sessions,
          {
            prompt: template ? templateKickoff(name, template, purpose) : own ? ownKickoff(name, own, purpose) : kickoffPromptFor(name, purpose),
            config,
            target,
            ...(input.chatId !== undefined ? { chatId: input.chatId } : {}),
            ...(input.onProgress ? { onProgress: input.onProgress } : {}),
            async beforeRun({ chatId, mutate }) {
              try {
                await mutate({ op: "renameChat", chatId, title: name });
              } catch (error) {
                throw userError(HIVE_ACTION.name, error);
              }
              try {
                await set(chatId, { species, spaceIds, githubRepos, ...(purpose !== undefined ? { purpose } : {}), ...(hue !== undefined ? { hue } : {}) }, HIVE_ACTION.add, extra);
              } catch (error) {
                core.localHive.delete(chatId);
                throw userError(HIVE_ACTION.add, error);
              }
            },
          },
          cloud,
        );
      } catch (error) {
        const e = error instanceof BackendError && (error.action === HIVE_ACTION.name || error.action === HIVE_ACTION.add) ? error : userError(HIVE_ACTION.create, error);
        throw e;
      }
    },

    set: (chatId, row) => set(chatId, row),

    remove(chatId) {
      return optimistic(chatId, null, () => core.mutate(HIVE_ACTION.remove, { op: "removeHiveBug", chatId }));
    },

    // Not optimistic: for a bug on a paired host the engine tells that host first and fails
    // the op when it can't, so the row changes only when the switch took.
    async setPullRequestNews(chatId, on) {
      await core.mutate(HIVE_ACTION.pullRequestNews, { op: "setHivePullRequestNews", chatId, on });
    },

    async setPaused(chatId, paused) {
      await core.mutate(paused ? HIVE_ACTION.pause : HIVE_ACTION.resume, { op: "setHivePaused", chatId, paused });
    },

    async pauseAll(chatIds, paused) {
      const action = paused ? HIVE_ACTION.pauseHive : HIVE_ACTION.resumeHive;
      const hive = core.workspace.get().hive;
      let failed: unknown;
      for (const chatId of chatIds) {
        if ((hive.find((b) => b.sessionId === chatId)?.paused === true) === paused) continue;
        try {
          await core.mutate(action, { op: "setHivePaused", chatId, paused });
        } catch (error) {
          failed ??= error;
        }
      }
      if (failed !== undefined) throw userError(action, failed);
    },

    async adopt(chatId, bugChatId) {
      await core.mutate(HIVE_ACTION.adopt, { op: "adoptIntoCrew", chatId, bugChatId });
    },

    async release(chatId) {
      await core.mutate(HIVE_ACTION.release, { op: "releaseFromCrew", chatId });
    },

    files(chatId) {
      let store = stores.get(chatId);
      if (!store) {
        store = pollingFiles(
          async () => {
            const host = hostOf(chatId);
            if (host === undefined || !core.routeTo(host, "host")) return undefined;
            return parseHomeFiles(await core.hostCall(host, HIVE_ACTION.files, "HiveFiles", { chatId }));
          },
          (cause) => userError(HIVE_ACTION.files, cause),
          core.clock,
        );
        stores.set(chatId, store);
      }
      return store;
    },

    async readFile(chatId, name) {
      const host = hostOf(chatId);
      if (host === undefined) throw new BackendError("notFound", HIVE_ACTION.files);
      const reply = await core.hostCall<{ content?: unknown }>(host, HIVE_ACTION.files, "HiveFiles", { chatId, file: name });
      if (typeof reply?.content !== "string") throw new BackendError("unknown", HIVE_ACTION.files, { raw: "HiveFiles answered without content" });
      return reply.content;
    },

    timers(chatId) {
      let store = timerStores.get(chatId);
      if (!store) {
        store = pollingStore(
          async () => {
            const host = hostOf(chatId);
            // Looking never wakes a stopped Cloud computer, and an offline one isn't asked.
            if (host === undefined || core.deviceView(host)?.presence !== "online" || !core.routeTo(host, "host")) return undefined;
            return parseTimersSnapshot(await core.hostCall(host, HIVE_ACTION.timers, "ListAutomations", {}));
          },
          (cause) => userError(HIVE_ACTION.timers, cause),
          core.clock,
          TIMERS_FRESH_MS,
        );
        timerStores.set(chatId, store);
      }
      return store;
    },

    async setTimerEnabled(chatId, id, on) {
      const action = on ? HIVE_ACTION.timerOn : HIVE_ACTION.timerOff;
      const host = hostOf(chatId);
      if (host === undefined) throw new BackendError("notFound", action);
      const params = { id, enabled: on };
      // The switch does something: a stopped Cloud computer starts (through the home engine).
      if (core.deviceView(host)?.isCloud === true && !core.routeTo(host, "host")) {
        await core.homeCall(action, "SetAutomationEnabled", { ...params, targetDeviceId: host, wakeCloudComputer: true }, wakeOpts(host));
      } else {
        await core.hostCall(host, action, "SetAutomationEnabled", { ...params, ...(core.deviceView(host)?.isCloud === true ? { wakeCloudComputer: true } : {}) }, wakeOpts(host));
      }
      // Read the host again for its new state (schedule.rs `flip_bug_timer`); a failed read keeps the last.
      const store = timerStores.get(chatId);
      if (store && core.routeTo(host, "host")) {
        try {
          store.set({ status: "ready", data: parseTimersSnapshot(await core.hostCall(host, HIVE_ACTION.timers, "ListAutomations", {})) });
        } catch {
          // The next poll tries again.
        }
      }
    },

    async setTidyNotes(chatId, on) {
      await core.mutate(HIVE_ACTION.tidy, { op: "setHiveTidyNotes", chatId, on });
    },

    async addLookAround(chatId) {
      const action = HIVE_ACTION.lookAround;
      const view = core.workspace.get().byId.get(chatId);
      const host = view?.deviceId;
      const store = timerStores.get(chatId);
      let known = store?.get().data;
      if (!view || host === undefined || view.chat.spaceId === undefined || !store || !known) throw new BackendError("rejected", action, { detail: "Its timers aren’t known yet. Open its Overview and try again." });
      // The snapshot may be old (another tab or the desktop may have added one since): read the host again when it can be reached.
      if (core.routeTo(host, "host")) {
        known = parseTimersSnapshot(await core.hostCall(host, HIVE_ACTION.timers, "ListAutomations", {}));
        store.set({ status: "ready", data: known });
      }
      if (hasLookAround(known, chatId)) return;
      const name = view.chat.title?.trim() || "this bug";
      const automation = lookAroundAutomation(name, chatId, view.chat.spaceId, view.chat.config?.harness ?? "claude-code", browserTz(), new Date(core.clock.now()).toISOString());
      const params = { automation, confirmFullAccess: false };
      const cloud = core.deviceView(host)?.isCloud === true;
      // Adding it does something: a stopped Cloud computer starts.
      const saved =
        cloud && !core.routeTo(host, "host")
          ? await core.homeCall<unknown>(action, "SaveAutomation", { ...params, targetDeviceId: host, wakeCloudComputer: true }, wakeOpts(host))
          : await core.hostCall<unknown>(host, action, "SaveAutomation", { ...params, ...(cloud ? { wakeCloudComputer: true } : {}) }, wakeOpts(host));
      const now = store.get();
      if (now.data) store.set({ ...now, data: withSaved(now.data, saved) });
    },

    async newConversation(bugChatId) {
      const action = HIVE_ACTION.conversation;
      const bug = core.workspace.get().byId.get(bugChatId);
      if (!bug) throw new BackendError("notFound", action);
      const chatId = uuid();
      const { autoApprove: _run, ...config } = bug.chat.config ?? ({} as Record<string, unknown>);
      // In the bug's place, with its agent (threads.rs `new_conversation`).
      const create: Record<string, unknown> = { op: "createChat", chatId, ...(bug.chat.spaceId !== undefined ? { spaceId: bug.chat.spaceId } : { deviceId: bug.deviceId }) };
      if (bug.chat.cwd !== undefined) create.cwd = bug.chat.cwd;
      if (bug.chat.config !== undefined) create.config = config;
      await core.mutate(action, create, wakeOpts(bug.deviceId));
      try {
        // The row stays in this account's registry; a host with a registry of its own is told first.
        await core.mutate(action, { op: "setHiveThread", chatId, bugChatId, targetDeviceId: bug.deviceId }, wakeOpts(bug.deviceId));
      } catch (error) {
        // A session with no place under the bug would be left behind in the Sessions list.
        void core.mutate(action, { op: "deleteChat", chatId, targetDeviceId: bug.deviceId }).catch(() => undefined);
        throw error;
      }
      return chatId;
    },

    async putOff(chatId, item, how) {
      const action = how === "restore" ? HIVE_ACTION.bringBack : HIVE_ACTION.putOff;
      const bug = core.workspace.get().hive.find((b) => b.sessionId === chatId);
      if (!bug) throw new BackendError("notFound", action);
      const shown = core.hiveLocal.snooze(chatId, withPutOff(bug.snoozed ?? [], bug.needs ?? [], item, how, core.clock.now()));
      core.recomputeLocal();
      try {
        await core.mutate(action, { op: "snoozeHiveNeed", chatId, item, ...(how === "restore" ? { restore: true } : how === "letGo" ? {} : { untilMs: how.until }) });
        shown.returned(core.clock.now());
      } catch (error) {
        shown.failed();
        core.recomputeLocal();
        throw error;
      }
    },

    async saveTemplate(template) {
      const checked = checkOwnTemplate(template);
      if ("problem" in checked) throw new BackendError("rejected", HIVE_ACTION.saveTemplate, { detail: checked.problem });
      const { id, name, description, purpose, rules, crew } = checked.template;
      await core.mutate(HIVE_ACTION.saveTemplate, { op: "saveHiveTemplate", id, name, description, purpose, rules, crew });
    },

    async removeTemplate(id) {
      await core.mutate(HIVE_ACTION.removeTemplate, { op: "removeHiveTemplate", id });
    },

    outcome(chatId) {
      let store = outcomeStores.get(chatId);
      if (!store) {
        store = pollingStore(
          async () => {
            const host = hostOf(chatId);
            const device = host !== undefined ? core.deviceView(host) : undefined;
            // Looking never wakes a stopped Cloud computer; an older host has none to give.
            if (host === undefined || device?.presence !== "online" || !keepsOutcomes(device) || !core.routeTo(host, "host")) return undefined;
            const reply = await core.hostCall<{ outcome?: unknown } | null>(host, HIVE_ACTION.outcome, "HiveOutcome", { chatId, action: { kind: "get" } });
            return { outcome: parseOutcome(chatId, reply?.outcome) ?? null };
          },
          (cause) => userError(HIVE_ACTION.outcome, cause),
          core.clock,
          OUTCOME_FRESH_MS,
        );
        outcomeStores.set(chatId, store);
      }
      return store;
    },

    async changeOutcome(chatId, action) {
      await askOutcome(chatId, OUTCOME_ACTION[action.kind], "HiveOutcome", { action });
    },

    async approveOutcome(chatId, { id, command, every, timeoutSecs, folder }) {
      // The dialog checks it too; nothing that can't be read on a screen leaves this tab.
      const problem = commandProblem(command);
      if (problem !== undefined) throw new BackendError("rejected", HIVE_ACTION.approveOutcome, { detail: problem });
      await askOutcome(chatId, HIVE_ACTION.approveOutcome, "ApproveHiveOutcome", { id, command, every, timeoutSecs, ...(folder !== undefined ? { folder } : {}) });
    },

    async writeFile(chatId, name, content, base) {
      if (!editable(name)) throw new BackendError("rejected", HIVE_ACTION.saveRules, { detail: EDIT_NOT_EDITABLE });
      const host = hostOf(chatId);
      if (host === undefined) throw new BackendError("notFound", HIVE_ACTION.saveRules);
      // The host answers for the bug it holds; one that isn't its host refuses (EDIT_NOT_A_BUG).
      const reply = await core.hostCall<unknown>(host, HIVE_ACTION.saveRules, "WriteHiveFile", { chatId, file: name, content, base });
      const [file] = parseHomeFiles({ files: [reply] }).files;
      if (!file) throw new BackendError("unknown", HIVE_ACTION.saveRules, { raw: "WriteHiveFile answered without a file" });
      return file;
    },
  };
}
