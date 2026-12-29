// What a bug needs the person for (H19, H20), what new bugs start from, first jobs, and the
// Hive page (H21), over the demo's workspace, which has one of each.
import { describe, expect, test } from "bun:test";
import { createDemoBackend } from "../../lib/backend/demo";
import { S } from "../../lib/backend/demo/data";
import { O } from "../../lib/backend/demo/fixtures/hive-outcomes";
import { settle } from "../../lib/backend/demo/test-helpers";
import { BUG_TEMPLATES } from "../../lib/model/hive-templates";
import { kickoffPrompt } from "../../lib/model/hive";
import type { HiveOutcome } from "../../lib/model/hive-outcome";
import { ASK_BUTTONS, askButtonLabel, bugNeeds, openLines, type LineNeed } from "./bugNeeds";
import { hiveRows, keepsTemplates, talksTo } from "./logic";
import { CARD_CREW, hivePage } from "./page/page";
import { TEMPLATES_SHOWN, choicesShown, fieldsAfterPick, templateChoices } from "./pickTemplate";
import { startersToShow } from "./starters";

const demo = () => createDemoBackend({ speed: 0 });
const lines = (needs: readonly { kind: string }[]) => needs.filter((n): n is LineNeed => n.kind === "digest");

describe("Needs you", () => {
  test("lines put off or let go aren't listed or counted anywhere, and come back when their time is up", async () => {
    const b = demo();
    const ws = b.workspace.get();
    const bug = ws.hive.find((h) => h.sessionId === S.lead)!;
    const now = bugNeeds(ws, S.lead);
    expect(now.putOff).toHaveLength(2);
    expect(lines(now.needs)).toHaveLength((bug.needs?.length ?? 0) - 2);
    const hidden = now.putOff.map((p) => p.item);
    expect(lines(now.needs).some((n) => hidden.includes(n.item))).toBe(false);
    expect(hiveRows(ws).find((r) => r.chatId === S.lead)?.line.attention).toBe(`${now.needs.length} need you`);
    expect(hivePage(ws, "sidebar").needs.find((n) => n.chatId === S.lead)?.needs).toHaveLength(now.needs.length);
    // Its time is up: open again by itself, with who listed it still beside it.
    const until = now.putOff.find((p) => p.until !== undefined)!;
    expect(openLines(bug, until.until!).items).toContain(until.item);
    expect(openLines(bug, until.until! - 1).items).not.toContain(until.item);
    // Put off one more, and bring it back.
    const item = lines(now.needs)[0]!.item;
    await b.hive.putOff(S.lead, item, "letGo");
    expect(bugNeeds(b.workspace.get(), S.lead).putOff).toHaveLength(3);
    await b.hive.putOff(S.lead, item, "restore");
    expect(lines(bugNeeds(b.workspace.get(), S.lead).needs).map((n) => n.item)).toEqual(lines(now.needs).map((n) => n.item));
    b.dispose();
  });

  test("a bug, or a conversation of its, that waits on its own question leads the Hive page and counts there", () => {
    const b = demo();
    const ws = b.workspace.get();
    const quiet = hivePage(ws, "sidebar").needs.find((n) => n.needs.length === 0)!.chatId;
    const asking = (id: string) => ({ ...ws, byId: new Map(ws.byId).set(id, { ...ws.byId.get(id)!, indicator: "awaitingInput" as const }) });
    const before = hivePage(ws, "needs");
    const page = hivePage(asking(quiet), "needs");
    expect(page.needs.find((n) => n.chatId === quiet)?.needs).toEqual([{ kind: "question", chatId: quiet }]);
    expect(page.count).toBe(before.count + 1);
    const at = (p: typeof page) => p.cards.findIndex((c) => c.row.chatId === quiet);
    expect(at(page)).toBeLessThan(page.cards.findIndex((c) => page.needs.find((n) => n.chatId === c.row.chatId)?.needs.length === 0));
    const thread = hivePage(asking(S.leadThread), "needs").needs.find((n) => n.chatId === S.lead)!;
    expect(thread.needs[0]).toMatchObject({ kind: "question", chatId: S.leadThread });
    b.dispose();
  });

  test("“Save as template…” is there only when the home engine keeps templates", () => {
    const b = demo();
    const ws = b.workspace.get();
    const home = b.connection.get().home.deviceId;
    expect(keepsTemplates(ws, home)).toBe(true);
    expect(keepsTemplates(ws, null)).toBe(false);
    const old = [...ws.deviceById.values()].find((d) => d.device.capabilities.length > 0 && !d.device.capabilities.includes("hive-outcomes-v1"))!;
    expect(keepsTemplates(ws, old.id)).toBe(false);
    b.dispose();
  });

  test("who listed a line stays beside it when lines before it are put off", () => {
    const bug = { needs: ["A", "B", "C"], needsFrom: ["b", "t1", "t2"], snoozed: [{ item: "a" }, { item: "b" }] };
    expect(openLines(bug, 0)).toEqual({ items: ["C"], from: ["t2"] });
    expect(openLines({ ...bug, needsFrom: ["t1"] }, 0).from).toBeUndefined();
  });

  test("the suggested answer keeps its place; a conversation's line has its choices and says who asked; a line's pull request is the crew's", () => {
    const b = demo();
    const all = lines(bugNeeds(b.workspace.get(), S.lead).needs);
    const suggested = all.find((n) => n.suggested !== undefined)!;
    expect(suggested.choices.length).toBeGreaterThan(1);
    expect(suggested.choices.join()).not.toContain("suggested");
    const thread = all.find((n) => n.from !== undefined)!;
    expect(thread.from).toBe(S.leadThread);
    expect(thread.choices.length).toBeGreaterThan(1);
    expect(thread.text).not.toContain("[");
    expect(all.find((n) => n.pull !== undefined)?.pull).toMatch(/^https:\/\/github\.com\/.+\/pull\/418$/);
    b.dispose();
  });

  test("what an outcome asks is the first line and is counted; its buttons never approve the command", () => {
    const b = demo();
    const ws = b.workspace.get();
    const ask = (id: string) => bugNeeds(ws, id).needs[0];
    const asks = [O.flaky, O.pageLoad, O.bundle, O.queries, O.triage].map((id) => {
      const need = ask(id);
      expect(hiveRows(ws).find((r) => r.chatId === id)?.line.attention).toBe("1 needs you");
      return need?.kind === "outcome" ? need.ask : undefined;
    });
    expect(asks).toEqual(["approveMeasure", "setGoal", "budgetSpent", "measureFailing", "reached"]);
    expect(bugNeeds(ws, S.lead).needs.some((n) => n.kind === "outcome")).toBe(false);
    const labels = Object.values(ASK_BUTTONS).flat().map((x) => askButtonLabel(x, {}));
    expect(labels).toContain("Review…");
    for (const label of labels) expect(label).not.toMatch(/approve|track/i);
    expect(askButtonLabel("setGoal", { target: 5 })).toBe("Edit goal…");
    // One the host answered, with no row.
    const polled: HiveOutcome = { ...ws.hiveOutcomes.find((o) => o.sessionId === O.flaky)!, sessionId: S.keeper };
    expect(bugNeeds(ws, S.keeper, polled).needs[0]?.kind).toBe("outcome");
    b.dispose();
  });
});

describe("the bug you talk to", () => {
  test("its own session and its conversations; not its crew, nor any other session", () => {
    const b = demo();
    const ws = b.workspace.get();
    expect(talksTo(ws, S.lead)?.name).toBe("Checkout");
    expect(talksTo(ws, S.leadThread)?.name).toBe("Checkout");
    expect(talksTo(ws, S.crewPrice)).toBeUndefined();
    expect(talksTo(ws, S.relay)).toBeUndefined();
    b.dispose();
  });
});

describe("what a new bug starts from", () => {
  const b = demo();
  const choices = templateChoices(b.workspace.get().hiveTemplates, "UTC");
  b.dispose();

  test("the person's own first, then all nine, each with what the dialog shows of it", () => {
    expect(choices.map((c) => c.own)).toEqual([true, ...BUG_TEMPLATES.map(() => false)]);
    expect(choices).toHaveLength(10);
    for (const c of choices.filter((x) => !x.own)) {
      expect(c.example).toBeTruthy();
      expect(c.rules.length).toBeGreaterThan(0);
    }
    expect(choices.some((c) => c.timers.some((t) => t.includes("UTC") && t.includes("waits for your approval")))).toBe(true);
  });

  test("the first few are in view, and the picked one wherever it is", () => {
    const last = choices[choices.length - 1]!;
    expect(choicesShown(choices, undefined, false)).toHaveLength(TEMPLATES_SHOWN);
    expect(choicesShown(choices, last.id, false).at(-1)?.id).toBe(last.id);
    expect(choicesShown(choices, undefined, true)).toHaveLength(10);
  });

  test("picking one fills what is empty or its predecessor's, and never what was typed", () => {
    const [own, qa] = [choices[0]!, choices[1]!];
    const first = fieldsAfterPick({ name: "", purpose: "" }, undefined, own);
    expect(first).toEqual({ name: own.name, purpose: own.purpose });
    expect(fieldsAfterPick(first, own, qa)).toEqual({ name: qa.name, purpose: qa.purpose });
    expect(fieldsAfterPick(first, own, undefined)).toEqual({ name: "", purpose: "" });
    expect(fieldsAfterPick({ name: "Scout", purpose: "Watch the API" }, undefined, qa)).toEqual({ name: "Scout", purpose: "Watch the API" });
    expect(fieldsAfterPick({ name: `${own.name} 2`, purpose: own.purpose }, own, qa)).toEqual({ name: `${own.name} 2`, purpose: qa.purpose });
  });
});

describe("first jobs", () => {
  const say = (role: "user" | "assistant", text: string) => ({ role, parts: [{ kind: "text" as const, id: "p", text }] });
  const entries = [say("user", kickoffPrompt("Scout")), say("assistant", "Hi, I’m Scout.")];
  const input = { template: "metric-optimizer", entries, pendingSends: 0, queued: 0, indicator: "idle" as const };
  const starters = BUG_TEMPLATES.find((t) => t.id === "metric-optimizer")!.starters;

  test("under its first reply while it rests and nobody has said anything", () => {
    expect(startersToShow(input)).toEqual(starters);
    expect(startersToShow({ ...input, indicator: "completed" })).toEqual(starters);
    expect(startersToShow({ ...input, entries: entries.slice(0, 1) })).toEqual([]);
    for (const indicator of ["working", "awaitingInput", "errored", undefined] as const) expect(startersToShow({ ...input, indicator })).toEqual([]);
  });
  test("gone once the person sent something, and for a bug from no template or one this build doesn't know", () => {
    expect(startersToShow({ ...input, entries: [...entries, say("user", "Hello")] })).toEqual([]);
    expect(startersToShow({ ...input, pendingSends: 1 })).toEqual([]);
    expect(startersToShow({ ...input, queued: 1 })).toEqual([]);
    for (const template of [undefined, "my-docs-release", "from-the-future"]) expect(startersToShow({ ...input, template })).toEqual([]);
  });
});

describe("the Hive page (H21)", () => {
  test("every bug the sidebar lists, in its order or those that need you first, each half in its order", () => {
    const b = demo();
    const ws = b.workspace.get();
    const sidebar = hiveRows(ws).map((r) => r.chatId);
    expect(hivePage(ws, "sidebar").cards.map((c) => c.row.chatId)).toEqual(sidebar);
    const page = hivePage(ws, "needs");
    const asking = new Set(page.needs.filter((n) => n.needs.length > 0).map((n) => n.chatId));
    expect(page.cards.map((c) => c.row.chatId)).toEqual([...sidebar.filter((id) => asking.has(id)), ...sidebar.filter((id) => !asking.has(id))]);
    expect(page.count).toBe(page.needs.reduce((n, x) => n + x.needs.length, 0));
    b.dispose();
  });
  test("a card: up to three crew, the rest counted, its outcome and budget, paused", () => {
    const b = demo();
    const card = (id: string) => hivePage(b.workspace.get(), "sidebar").cards.find((c) => c.row.chatId === id)!;
    const lead = card(S.lead);
    expect(lead.crew).toHaveLength(CARD_CREW);
    expect(lead.more).toBeGreaterThan(0);
    expect(lead.outcome).toMatchObject({ title: "Abandoned checkouts", budget: { line: "31 of 60 turns this week", spent: false } });
    expect(card(O.bundle).outcome?.budget).toMatchObject({ share: 1, spent: true });
    expect(card(O.flaky).outcome).toEqual({ title: "Flaky failures a week", line: undefined });
    expect(card(S.keeper).paused).toBe(true);
    b.dispose();
  });
});

describe("the demo's actions change it as the live ones would", () => {
  test("approve, set a goal, add turns, end", async () => {
    const b = demo();
    const of = (id: string) => b.workspace.get().hiveOutcomes.find((o) => o.sessionId === id);
    await b.hive.approveOutcome(O.flaky, { id: "o-flaky", command: "echo 14", every: "hour", timeoutSecs: 30 });
    expect(of(O.flaky)).toMatchObject({ status: "tracking", command: "echo 14", every: "hour", timeoutSecs: 30 });
    await b.hive.changeOutcome(O.pageLoad, { kind: "setGoal", id: "o-page-load", target: 2.5, weeklyTurns: 30 });
    expect(of(O.pageLoad)).toMatchObject({ status: "active", target: 2.5, weeklyTurns: 30 });
    await b.hive.changeOutcome(O.bundle, { kind: "addTurns", id: "o-bundle", turns: 20 });
    expect(bugNeeds(b.workspace.get(), O.bundle).needs).toEqual([]);
    await b.hive.changeOutcome(O.triage, { kind: "end", id: "o-triage" });
    expect(of(O.triage)).toBeUndefined();
    await settle();
    b.dispose();
  });
});
