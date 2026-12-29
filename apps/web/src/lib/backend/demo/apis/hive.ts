// The demo's Hive (apis/hive.ts): its rows live in the demo backend (`deps.hive`), a new
// bug is a demo session that greets, and Checkout and Docs keeper have files in their
// homes. A bug made in the demo has an empty home, as a new one on a real computer does
// until its first run.
//
// `?demoFail=` kinds:
//   hive        changing or taking a bug out of the Hive fails (pause, pull request news,
//               moving a session into a crew or out of it too)
//   hiveFiles   the bug's host can't list or read its files
//   hiveEdit    saving RULES.md or CREW.md finds the file changed meanwhile
//   hiveTimers  the bug’s host can’t list its automations, or turn a timer on or off
//   hiveOutcome the bug's host can't change its outcome (goal, turns, measure, end)
//   hiveApprove this browser may not approve a measurement on the bug's host (no `admin`)

import { cleanGithubRepos, cleanHue, cleanSpaceIds, kickoffPromptFor, shownText, type HiveBug, type HomeFile, type HomeFiles } from "../../../model/hive";
import { EDIT_CONFLICT, EDIT_MAX, EDIT_NOT_EDITABLE, EDIT_TOO_LARGE, editable, editedText } from "../../../model/hive-edit";
import { cleanPurpose } from "../../../model/hive-purpose";
import { withPutOff } from "../../../model/hive-needs";
import { MAX_POINTS, cleanMeasureSecs, cleanWeeklyTurns, commandProblem, dayOf, latestValue, metBy, turnsUsed, weekOf, type HiveOutcome } from "../../../model/hive-outcome";
import { MAX_OWN_TEMPLATES, OWN_TOO_MANY, checkOwnTemplate, ownKickoff } from "../../../model/hive-own-templates";
import { browserTz, findTemplate, templateKickoff } from "../../../model/hive-templates";
import { HIVE_ACTION, TIMERS_FRESH_MS, pollingFiles, pollingStore, type BugRowInput, type HiveApi } from "../../apis/hive";
import { hasLookAround, lookAroundAutomation, parseTimersSnapshot, type TimersSnapshot } from "../../../model/hive-schedule";
import type { Store } from "../../../store";
import type { Loadable } from "../../backend";
import { BackendError } from "../../errors";
import { S } from "../data";
import type { DemoApiDeps } from "./deps";

const MIN = 60_000;

const RULES = "# Rules\n\n- Never merge without a review.\n- Ask before touching the payment provider’s settings.\n";
const CREW = "# Crew\n\n- Run the tests before you report.\n- Say what you didn’t try.\n";
const NOTES =
  "# Checkout\n\nWhat it is for: the checkout flow in kestrel.\n\n## Plan\n\n- Rounding in the cart, then VAT for EU orders.\n- A review of the payment retries before anything merges.\n\n## Decisions\n\n- 2026-11-16: prices round half-even, per line.\n";
const REPORT =
  "# Checkout button copy\n\nThe button says “Pay now” on every step; the last step now says “Place order”.\n\nNeeds from you: nothing.\n\nWorth knowing: the copy lives in `web/src/i18n/en.json`, not in the component.\n";
// The reports two settled crew sessions left (H9's Done): named as the engine names them, `<title>-<first 8 letters and digits of the id>`.
const COUPONS_REPORT =
  "# Coupon codes at checkout\n\nIts result: done\nCodes apply before tax; an expired code says so under the field.\nBranch: halterio/bold-crane\nPull request: https://github.com/fennel-labs-halterio-demo/kestrel/pull/409\n";
const SPINNER_REPORT = "# Spinner on slow payments\n\nIts last reply:\n- The pay button shows a spinner after 300 ms and can’t be pressed twice.\n";
// A playbook the lead saved (H17): its front matter is for skill readers, the view drops it.
const RELEASE_PLAYBOOK =
  '---\nname: release\ndescription: "Cut a checkout release: tests, the changelog page, then the tag."\n---\n\n# Release\n\n- Run the checkout tests on main.\n- Write the changelog page before the tag.\n- Tag from main, never from a branch.\n';

function fixtures(): Readonly<Record<string, Readonly<Record<string, string>>>> {
  return {
    [S.lead]: {
      "RULES.md": RULES,
      "CREW.md": CREW,
      "NOTES.md": NOTES,
      "reports/checkout-button-copy-5e0b7a11.md": REPORT,
      "reports/coupon-codes-at-checkout-c0d3a9e1.md": COUPONS_REPORT,
      "reports/spinner-on-slow-payments-b7f05c22.md": SPINNER_REPORT,
      "playbooks/release/SKILL.md": RELEASE_PLAYBOOK,
    },
    [S.keeper]: { "RULES.md": "# Rules\n\n- Every release gets a changelog page before the tag.\n", "NOTES.md": "# Docs keeper\n\nWhat it is for: the docs site.\n" },
  };
}

export function hive(deps: DemoApiDeps): HiveApi {
  // Written to by an edit (RULES.md, CREW.md): a copy per demo backend.
  const homes: Record<string, Record<string, string>> = Object.fromEntries(Object.entries(fixtures()).map(([id, files]) => [id, { ...files }]));
  /** When this demo wrote a file, by `<chatId>/<name>`. */
  const saved = new Map<string, number>();
  const written: Record<string, number> = {
    "RULES.md": 2 * 24 * 60 * MIN,
    "CREW.md": 2 * 24 * 60 * MIN,
    "NOTES.md": 9 * MIN,
    "reports/checkout-button-copy-5e0b7a11.md": 2 * 60 * MIN,
    "reports/coupon-codes-at-checkout-c0d3a9e1.md": 26 * 60 * MIN,
    "reports/spinner-on-slow-payments-b7f05c22.md": 3 * 24 * 60 * MIN,
    "playbooks/release/SKILL.md": 5 * 24 * 60 * MIN,
  };
  // Checkout's computer's automations (H8): two timers that message it, one off; a webhook
  // (H15); one an agent proposed; and one for another session, which its Schedule leaves out.
  const iso = (ms: number) => new Date(ms).toISOString();
  const tomorrowNine = (() => {
    const d = new Date(deps.t0);
    return new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1, 9, 0).getTime();
  })();
  const message = (id: string, name: string, enabled: boolean, triggers: unknown[], prompt: string, chat: string = S.lead) => ({
    id,
    name,
    enabled,
    projectId: "sp-kestrel",
    triggers,
    action: { kind: "message_chat", chat, harness: "claude-code", prompt },
  });
  const demoAutomations = {
    automations: [
      {
        automation: message("auto-morning", "Checkout: Morning look", true, [{ kind: "schedule", preset: "weekdays", time: "09:00", tz: "Europe/Zurich" }, { kind: "manual" }], "Look over the crew and tell me what’s stuck."),
        nextRunAt: iso(tomorrowNine),
        lastRun: { id: "run-1", automationId: "auto-morning", status: "settled", outcome: "done", createdAt: iso(deps.t0 - 24 * 60 * MIN) },
        running: 0,
      },
      {
        automation: message("auto-hook", "Checkout: from the payment provider", true, [{ kind: "manual", webhook: { hookId: "whk_demo1", signed: true } }], "A payment webhook arrived; look at it."),
        lastRun: { id: "run-2", automationId: "auto-hook", status: "skipped", skipReason: { code: "rate_limited" }, createdAt: iso(deps.t0 - 3 * 60 * MIN) },
        running: 0,
      },
      {
        automation: message("auto-notes", "Checkout: Release notes draft", false, [{ kind: "schedule", preset: "weekly", time: "15:00", days: ["fri"], tz: "Europe/Zurich" }], "Draft the notes."),
        running: 0,
      },
      { automation: { ...message("auto-other", "Nightly: run the suite", true, [{ kind: "schedule", preset: "daily", time: "02:00" }], "Run it."), action: { kind: "new_chat", harness: "claude-code", prompt: "" } }, running: 0 },
    ],
    pending: [{ id: "chg-1", proposed: message("", "Checkout: Pull requests to review", false, [{ kind: "schedule", preset: "weekdays", time: "10:00" }], "Look for pull requests."), createdAt: iso(deps.t0 - 30 * MIN) }],
    webhooks: true,
  };
  const timerStores = new Map<string, Store<Loadable<TimersSnapshot>>>();
  // Checkout tidies its notes at night (H14): last night's tidy-up took them from 18 KB.
  const tidied = { atMs: deps.t0 - 9 * 60 * MIN, before: 18 * 1024 + 300, after: NOTES.length };
  const listing = (chatId: string): HomeFiles => {
    const files: HomeFile[] = Object.entries(homes[chatId] ?? {}).map(([name, text]) => ({
      name,
      bytes: text.length,
      modifiedMs: saved.get(`${chatId}/${name}`) ?? deps.t0 - (written[name] ?? 60 * MIN),
      // A playbook's preview has no front matter (hive::list).
      preview: shownText(name, text).slice(0, 400),
      ...(chatId === S.lead && name === "NOTES.md" ? { tidied } : {}),
    }));
    // As the host lists them (engine hive.rs `list`): its own files, then the playbooks by name, then the reports newest first.
    const OWN = ["DIGEST.md", "RULES.md", "CREW.md", "NOTES.md"];
    const rank = (name: string) => (name.startsWith("reports/") ? 10 : name.startsWith("playbooks/") ? 5 : OWN.indexOf(name));
    files.sort((a, b) => rank(a.name) - rank(b.name) || (rank(a.name) === 5 ? a.name.localeCompare(b.name) : b.modifiedMs - a.modifiedMs));
    return { home: `/Users/mara/Library/Application Support/Halterio/hive/${chatId}`, files };
  };
  const rowOf = (chatId: string, row: BugRowInput) => ({
    species: row.species,
    spaceIds: cleanSpaceIds(row.spaceIds, deps.chat(chatId)?.spaceId),
    githubRepos: cleanGithubRepos(row.githubRepos),
  });
  const rowNow = (chatId: string) => deps.hive.list().find((b) => b.sessionId === chatId);
  /** Change one bug's row, as an op that writes only its own field does. */
  const patch = async (chatId: string, action: string, change: (bug: HiveBug) => HiveBug) => {
    deps.check(action, "hive", "The demo was asked to fail this.");
    await deps.sleep(150);
    const was = rowNow(chatId);
    if (!was) throw new BackendError("rejected", action, { detail: "That session isn’t in the Hive." });
    deps.hive.set(chatId, change(was));
  };
  const stores = new Map<string, ReturnType<HiveApi["files"]>>();

  const set = async (chatId: string, row: BugRowInput, action: string = HIVE_ACTION.change) => {
    deps.check(action, "hive", "The demo was asked to fail this.");
    await deps.sleep(150);
    const was = rowNow(chatId);
    const { purpose: _purpose, hue: _hue, ...kept } = was ?? { purpose: undefined, hue: undefined };
    const hue = row.hue !== undefined ? cleanHue(row.hue) : was?.hue;
    const purpose = row.purpose !== undefined ? cleanPurpose(row.purpose) : was?.purpose;
    deps.hive.set(chatId, { ...kept, sessionId: chatId, ...rowOf(chatId, row), createdAt: was?.createdAt ?? deps.now(), ...(purpose !== undefined ? { purpose } : {}), ...(hue !== undefined ? { hue } : {}) });
  };

  /** The bug's outcome `id`, which its host must know. */
  const outcomeNow = (chatId: string, id: string, action: string): HiveOutcome => {
    const outcome = deps.hiveOutcomes.get(chatId);
    if (!outcome || outcome.id !== id) throw new BackendError("rejected", action, { detail: "That outcome is gone." });
    return outcome;
  };
  /** Its host measures it: a moment as "Measuring…", then one more point, near the last (the first is the baseline). */
  const measure = async (chatId: string, id: string) => {
    if (!(await deps.sleep(1_800))) return;
    const o = deps.hiveOutcomes.get(chatId);
    if (!o || o.id !== id) return;
    const last = latestValue(o);
    const step = o.better === "lower" ? -1 : 1;
    const value = last === undefined ? 14 : Math.max(0, Math.round((last + step * Math.max(Math.abs(last) * 0.02, 0.1)) * 10) / 10);
    const { failure: _failure, ...rest } = o;
    const next: HiveOutcome = { ...rest, measuring: false, failures: 0, baseline: o.baseline ?? value, points: [...o.points, { at: deps.now(), value }].slice(-MAX_POINTS) };
    deps.hiveOutcomes.set(chatId, next.status === "active" && metBy(next, value) ? { ...next, status: "reached" } : next);
  };
  const outcomeStores = new Map<string, ReturnType<HiveApi["outcome"]>>();

  return {
    async create(input) {
      const { name, species, spaceIds, githubRepos, target, config, hue } = input;
      const purpose = cleanPurpose(input.purpose);
      // A template (H7) changes the kickoff; the demo keeps no RULES.md for it.
      const template = findTemplate(input.template);
      const own = template ? undefined : deps.hiveTemplates.list().find((t) => t.id === input.template);
      return deps.createSession({
        prompt: template ? templateKickoff(name, template, purpose) : own ? ownKickoff(name, own, purpose) : kickoffPromptFor(name, purpose),
        config,
        target,
        ...(input.chatId !== undefined ? { chatId: input.chatId } : {}),
        ...(input.onProgress ? { onProgress: input.onProgress } : {}),
        async beforeRun({ chatId, mutate }) {
          await mutate({ op: "renameChat", chatId, title: name });
          await set(chatId, { species, spaceIds, githubRepos, ...(purpose !== undefined ? { purpose } : {}), ...(hue !== undefined ? { hue } : {}) }, HIVE_ACTION.add);
          const row = rowNow(chatId);
          if (row && (template ?? own)) deps.hive.set(chatId, { ...row, template: (template ?? own)?.id ?? "" });
        },
      });
    },
    set: (chatId, row) => set(chatId, row),
    async remove(chatId) {
      deps.check(HIVE_ACTION.remove, "hive", "The demo was asked to fail this.");
      await deps.sleep(120);
      deps.hive.set(chatId, null);
    },
    setPullRequestNews: (chatId, on) =>
      patch(chatId, HIVE_ACTION.pullRequestNews, (bug) => {
        const { pullRequestNews: _news, ...rest } = bug;
        return on ? rest : { ...rest, pullRequestNews: false };
      }),
    setPaused: (chatId, paused) =>
      patch(chatId, paused ? HIVE_ACTION.pause : HIVE_ACTION.resume, (bug) => {
        // Resumed, what waited is delivered as one message: nothing is held any more.
        const { paused: _paused, held: _held, ...rest } = bug;
        return paused ? { ...rest, paused: true, ...(bug.held !== undefined ? { held: bug.held } : {}) } : rest;
      }),
    async pauseAll(chatIds, paused) {
      const action = paused ? HIVE_ACTION.pauseHive : HIVE_ACTION.resumeHive;
      for (const chatId of chatIds) {
        if ((rowNow(chatId)?.paused === true) === paused) continue;
        await patch(chatId, action, (bug) => {
          const { paused: _paused, held: _held, ...rest } = bug;
          return paused ? { ...rest, paused: true } : rest;
        });
      }
    },
    async adopt(chatId, bugChatId) {
      deps.check(HIVE_ACTION.adopt, "hive", "The demo was asked to fail this.");
      await deps.sleep(150);
      const chat = deps.chat(chatId);
      if (!chat || chat.parentChatId !== undefined || rowNow(chatId)) throw new BackendError("rejected", HIVE_ACTION.adopt, { detail: "Only a session of its own can join a crew." });
      if (!rowNow(bugChatId)) throw new BackendError("rejected", HIVE_ACTION.adopt, { detail: "That session isn’t in the Hive." });
      deps.setParent(chatId, bugChatId);
    },
    async release(chatId) {
      deps.check(HIVE_ACTION.release, "hive", "The demo was asked to fail this.");
      await deps.sleep(150);
      const parent = deps.chat(chatId)?.parentChatId;
      if (parent === undefined || !rowNow(parent)) throw new BackendError("rejected", HIVE_ACTION.release, { detail: "That session isn’t in a crew." });
      deps.setParent(chatId, undefined);
    },
    files(chatId) {
      let store = stores.get(chatId);
      if (!store) {
        store = pollingFiles(
          async () => {
            const chat = deps.chat(chatId);
            if (!chat || deps.presence(chat.deviceId) !== "online") return undefined;
            deps.check(HIVE_ACTION.files, "hiveFiles", "The bug’s computer couldn’t read its home.");
            return deps.later(() => listing(chatId), 200);
          },
          (cause) => (cause instanceof BackendError ? cause : new BackendError("unknown", HIVE_ACTION.files)),
        );
        stores.set(chatId, store);
      }
      return store;
    },
    async readFile(chatId, name) {
      deps.check(HIVE_ACTION.files, "hiveFiles", "The bug’s computer couldn’t read its home.");
      deps.checkHost(chatId, HIVE_ACTION.files);
      const text = homes[chatId]?.[name];
      if (text === undefined) throw new BackendError("rejected", HIVE_ACTION.files, { detail: `There is no file "${name}" to read.` });
      return deps.later(text, 160);
    },
    timers(chatId) {
      let store = timerStores.get(chatId);
      if (!store) {
        store = pollingStore(
          async () => {
            const chat = deps.chat(chatId);
            if (!chat || deps.presence(chat.deviceId) !== "online") return undefined;
            deps.check(HIVE_ACTION.timers, "hiveTimers", "The bug’s computer couldn’t list its automations.");
            return deps.later(() => parseTimersSnapshot(demoAutomations), 200);
          },
          (cause) => (cause instanceof BackendError ? cause : new BackendError("unknown", HIVE_ACTION.timers)),
          undefined,
          TIMERS_FRESH_MS,
        );
        timerStores.set(chatId, store);
      }
      return store;
    },
    async setTimerEnabled(chatId, id, on) {
      const action = on ? HIVE_ACTION.timerOn : HIVE_ACTION.timerOff;
      deps.check(action, "hiveTimers", "The bug’s computer couldn’t change the automation.");
      await deps.sleep(200);
      const view = demoAutomations.automations.find((v) => v.automation.id === id);
      if (!view) throw new BackendError("rejected", action, { detail: "That automation is gone." });
      view.automation.enabled = on;
      // Read again at once, as the next poll would.
      timerStores.get(chatId)?.set({ status: "ready", data: parseTimersSnapshot(demoAutomations) });
    },
    setTidyNotes: (chatId, on) =>
      patch(chatId, HIVE_ACTION.tidy, (bug) => {
        const { tidyNotes: _tidy, ...rest } = bug;
        return on ? { ...rest, tidyNotes: true } : rest;
      }),
    async addLookAround(chatId) {
      deps.check(HIVE_ACTION.lookAround, "hiveTimers", "The bug’s computer couldn’t save the automation.");
      await deps.sleep(200);
      const chat = deps.chat(chatId);
      if (!chat?.spaceId) throw new BackendError("rejected", HIVE_ACTION.lookAround, { detail: "It has no project to look around in." });
      if (hasLookAround(parseTimersSnapshot(demoAutomations), chatId)) return;
      const automation = { ...lookAroundAutomation(chat.title ?? "this bug", chatId, chat.spaceId, chat.config?.harness ?? "claude-code", browserTz(), new Date(deps.now()).toISOString()), id: `auto-look-${chatId}` };
      (demoAutomations.automations as unknown[]).push({ automation, running: 0 });
      timerStores.get(chatId)?.set({ status: "ready", data: parseTimersSnapshot(demoAutomations) });
    },
    async newConversation(bugChatId) {
      deps.check(HIVE_ACTION.conversation, "hive", "The demo was asked to fail this.");
      await deps.sleep(200);
      const bug = deps.chat(bugChatId);
      if (!bug || !rowNow(bugChatId)) throw new BackendError("rejected", HIVE_ACTION.conversation, { detail: "That bug isn’t in the Hive." });
      const chatId = `conv-${Math.floor(deps.now()).toString(36)}`;
      const { title: _t, lastMessagePreview: _p, lastMessageAt: _m, parentChatId: _parent, ...place } = bug;
      deps.addChat({ ...place, id: chatId, archived: false, createdAt: deps.now(), lastSeenAt: deps.now() });
      deps.hiveThreads.set(chatId, { sessionId: chatId, bugId: bugChatId, createdAt: deps.now() });
      return chatId;
    },
    putOff: (chatId, item, how) =>
      patch(chatId, how === "restore" ? HIVE_ACTION.bringBack : HIVE_ACTION.putOff, (bug) => {
        const { snoozed = [], ...rest } = bug;
        const next = withPutOff(snoozed, bug.needs ?? [], item, how, deps.now());
        return next.length > 0 ? { ...rest, snoozed: next } : rest;
      }),
    async saveTemplate(template) {
      const action = HIVE_ACTION.saveTemplate;
      deps.check(action, "hive", "The demo was asked to fail this.");
      await deps.sleep(150);
      const checked = checkOwnTemplate(template);
      if ("problem" in checked) throw new BackendError("rejected", action, { detail: checked.problem });
      const all = deps.hiveTemplates.list();
      const was = all.find((t) => t.id === template.id);
      if (!was && all.length >= MAX_OWN_TEMPLATES) throw new BackendError("rejected", action, { detail: OWN_TOO_MANY });
      deps.hiveTemplates.set(template.id, { ...checked.template, createdAt: was?.createdAt ?? deps.now() });
    },
    async removeTemplate(id) {
      deps.check(HIVE_ACTION.removeTemplate, "hive", "The demo was asked to fail this.");
      await deps.sleep(120);
      deps.hiveTemplates.set(id, null);
    },
    outcome(chatId) {
      let store = outcomeStores.get(chatId);
      if (!store) {
        store = pollingStore(
          async () => {
            const chat = deps.chat(chatId);
            return chat && deps.presence(chat.deviceId) === "online" ? { outcome: deps.hiveOutcomes.get(chatId) ?? null } : undefined;
          },
          (cause) => (cause instanceof BackendError ? cause : new BackendError("unknown", HIVE_ACTION.outcome)),
        );
        outcomeStores.set(chatId, store);
      }
      return store;
    },
    async changeOutcome(chatId, change) {
      const action = { setGoal: HIVE_ACTION.setGoal, addTurns: HIVE_ACTION.addTurns, measureNow: HIVE_ACTION.measureNow, end: HIVE_ACTION.endOutcome }[change.kind];
      deps.check(action, "hiveOutcome", "The demo was asked to fail this.");
      deps.checkHost(chatId, action);
      await deps.sleep(200);
      const o = outcomeNow(chatId, change.id, action);
      const today = dayOf(deps.now());
      switch (change.kind) {
        case "setGoal": {
          const next: HiveOutcome = { ...o, target: change.target, weeklyTurns: cleanWeeklyTurns(change.weeklyTurns), week: weekOf(today), turnsUsed: turnsUsed(o, today), status: "active" };
          const last = latestValue(o);
          deps.hiveOutcomes.set(chatId, last !== undefined && metBy(next, last) ? { ...next, status: "reached" } : next);
          return;
        }
        case "addTurns":
          deps.hiveOutcomes.set(chatId, { ...o, extraTurns: o.extraTurns + change.turns });
          return;
        case "measureNow":
          deps.hiveOutcomes.set(chatId, { ...o, measuring: true });
          void measure(chatId, o.id);
          return;
        case "end":
          deps.hiveOutcomes.set(chatId, null);
      }
    },
    async approveOutcome(chatId, approval) {
      const action = HIVE_ACTION.approveOutcome;
      if (deps.failing("hiveApprove")) throw new BackendError("scope", action, { detail: "admin", deviceName: "Mara’s MacBook Pro" });
      deps.check(action);
      deps.checkHost(chatId, action);
      await deps.sleep(200);
      const o = outcomeNow(chatId, approval.id, action);
      const problem = commandProblem(approval.command);
      if (problem !== undefined) throw new BackendError("rejected", action, { detail: problem });
      deps.hiveOutcomes.set(chatId, { ...o, command: approval.command.trim(), every: approval.every, timeoutSecs: cleanMeasureSecs(approval.timeoutSecs), status: "tracking", measuring: true });
      void measure(chatId, o.id);
    },
    async writeFile(chatId, name, content, base) {
      // `?demoFail=hiveEdit`: the host refuses as an engine does when the file changed meanwhile.
      if (!editable(name)) throw new BackendError("rejected", HIVE_ACTION.saveRules, { detail: EDIT_NOT_EDITABLE });
      deps.check(HIVE_ACTION.saveRules, "hiveEdit", EDIT_CONFLICT);
      deps.checkHost(chatId, HIVE_ACTION.saveRules);
      await deps.sleep(250);
      const home = homes[chatId] ?? (homes[chatId] = {});
      const text = editedText(content);
      const now = home[name] ?? "";
      // A retried save of the same text succeeds (hive_edit::write).
      if (now !== base && now !== text) throw new BackendError("rejected", HIVE_ACTION.saveRules, { detail: EDIT_CONFLICT });
      if (text.length > EDIT_MAX) throw new BackendError("rejected", HIVE_ACTION.saveRules, { detail: EDIT_TOO_LARGE });
      home[name] = text;
      saved.set(`${chatId}/${name}`, deps.now());
      return { name, bytes: text.length, modifiedMs: deps.now(), preview: text.slice(0, 400) };
    },
  };
}
