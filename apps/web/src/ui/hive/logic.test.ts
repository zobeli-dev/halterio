// The Hive section and the bug dialog's decisions: shell/hive.rs `hive_rows`,
// shell/hive/dialog.rs `plan_new_bug` and `home_line`, adapted to a browser.
import { describe, expect, test } from "bun:test";
import type { HiveBug, HiveThread } from "../../lib/model/hive";
import type { Chat, Device, GithubRepo, Session, Space } from "../../lib/model/types";
import { buildSidebar, buildWorkspace } from "../../lib/model/view";
import { hiveCandidate, hiveRows, homeLine, listedFor, matching, pickSummary, picksOf, planNewBug, planTarget, projectRows, repoRows, type PlanInput } from "./logic";

const NOW = 1_794_388_443_000;
const MIN = 60_000;

const device = (id: string, name: string, platform = "macos"): Device => ({ id, name, platform, capabilities: [], lastSeenAt: NOW });
const space = (id: string, deviceId: string, repo: string, age = 1000): Space => ({ id, deviceId, path: `/src/${repo}`, gitDetected: true, repositoryId: `github.com/me/${repo}`, githubRepo: `me/${repo}`, createdAt: NOW - age });
const chat = (id: string, over: Partial<Chat> = {}): Chat => ({ id, deviceId: "mac", archived: false, createdAt: NOW - 60 * MIN, lastMessageAt: NOW - 5 * MIN, spaceId: "web-mac", ...over });
const session = (chatId: string, status: Session["status"]): Session => ({ chatId, deviceId: "mac", status, updatedAt: NOW, startedAt: NOW - MIN, runningSubagents: 0 });
const bug = (sessionId: string, at: number, species: HiveBug["species"] = "bee"): HiveBug => ({ sessionId, species, spaceIds: [], githubRepos: [], createdAt: at });

function workspace(over: { chats?: Chat[]; sessions?: Session[]; hive?: HiveBug[]; hiveThreads?: HiveThread[]; offline?: string[]; cloud?: boolean } = {}) {
  const devices = [device("mac", "Mara’s Mac"), device("box", "build-box", "linux"), ...(over.cloud ? [device("cloud-cc-1", "Cloud computer", "cloud")] : [])];
  const presence = new Map(devices.filter((d) => !(over.offline ?? []).includes(d.id)).map((d) => [d.id, NOW]));
  return buildWorkspace({
    devices,
    spaces: [space("web-mac", "mac", "web", 2000), space("web-box", "box", "web"), space("api-box", "box", "api"), ...(over.cloud ? [space("web-cloud", "cloud-cc-1", "web")] : [])],
    chats: over.chats ?? [],
    sessions: over.sessions ?? [],
    presence,
    hive: over.hive ?? [],
    hiveThreads: over.hiveThreads ?? [],
    now: NOW,
  });
}

describe("the section", () => {
  test("bugs leave the session list and are listed oldest first, crew under them", () => {
    const ws = workspace({
      chats: [
        chat("lead", { title: "Checkout" }),
        chat("alone", { title: "Docs keeper", lastMessagePreview: "Noted.", lastSeenAt: NOW }),
        chat("plain", { title: "A session" }),
        chat("c1", { parentChatId: "lead", title: "VAT", lastMessageAt: NOW - 9 * MIN }),
        chat("c2", { parentChatId: "lead", title: "Rounding", lastMessageAt: NOW - MIN }),
        chat("c3", { parentChatId: "lead", lastMessagePreview: "Review the\nretries", lastMessageAt: NOW - 2 * MIN }),
        chat("c4", { parentChatId: "lead", title: "Copy", lastMessageAt: NOW - 3 * MIN }),
        chat("c5", { parentChatId: "lead", title: "Flags", lastMessageAt: NOW - 4 * MIN }),
        chat("c6", { parentChatId: "lead", title: "Settled one", archived: true }),
      ],
      sessions: [session("c1", "awaitingInput"), session("c2", "working")],
      hive: [bug("lead", 20), bug("alone", 10, "ladybug"), bug("gone", 5)],
    });
    const rows = hiveRows(ws);
    expect(rows.map((r) => r.chatId)).toEqual(["alone", "lead"]);
    expect(rows[0]).toMatchObject({ name: "Docs keeper", species: "ladybug", status: "idle", line: { quiet: "Noted." }, crew: [], more: 0 });
    const lead = rows[1];
    expect(lead?.line).toEqual({ attention: "1 needs you", quiet: "1 running" });
    expect(lead?.status).toBe("awaitingInput");
    // Needs you first, then the most recent; four shown, one more.
    expect(lead?.crew.map((c) => c.chatId)).toEqual(["c1", "c2", "c3", "c4"]);
    expect(lead?.crew[2]?.title).toBe("Review the retries");
    expect(lead?.more).toBe(1);
    expect(lead?.crew[3]?.age).toBe("3m");

    const listed = buildSidebar(ws).groups.flatMap((g) => g.sessions.map((s) => s.id));
    expect(listed).toEqual(["plain"]);
    expect(ws.byId.get("lead")?.bug?.species).toBe("bee");
    expect(ws.byId.get("plain")?.bug).toBeUndefined();
  });

  test("“N more” counts the conversations beyond the three shown as well as the crew (hive.rs `hive_rows`)", () => {
    const threads = ["t1", "t2", "t3", "t4", "t5"];
    const ws = workspace({
      chats: [chat("lead", { title: "Checkout" }), ...threads.map((id) => chat(id, { title: id })), chat("c1", { parentChatId: "lead" }), chat("c2", { parentChatId: "lead" })],
      hive: [bug("lead", 20)],
      hiveThreads: threads.map((sessionId, i) => ({ sessionId, bugId: "lead", createdAt: NOW - (10 - i) * MIN })),
    });
    const [lead] = hiveRows(ws);
    expect(lead?.threads.map((t) => t.chatId)).toEqual(["t1", "t2", "t3"]);
    expect(lead?.crew).toHaveLength(2);
    expect(lead?.more).toBe(2);
  });

  test("a conversation that waits on the person needs you and isn’t running (bug_line_with)", () => {
    const ws = workspace({
      chats: [chat("lead", { title: "Checkout" }), chat("t1", { title: "Morning check" })],
      sessions: [session("t1", "awaitingInput")],
      hive: [bug("lead", 20)],
      hiveThreads: [{ sessionId: "t1", bugId: "lead", createdAt: NOW - MIN }],
    });
    const [lead] = hiveRows(ws);
    expect(lead?.line).toEqual({ attention: "1 needs you" });
    expect(lead?.status).toBe("awaitingInput");
  });

  test("a side chat can't be a bug; settled, snoozed or filtered out it isn't in the Hive", () => {
    const ws = workspace({
      chats: [chat("side", { parentChatId: "x" }), chat("x"), chat("settled", { archived: true }), chat("other", { spaceId: "api-box", deviceId: "box" })],
      hive: [bug("side", 1), bug("settled", 2), bug("other", 3)],
    });
    expect(ws.hive.map((b) => b.sessionId)).toEqual(["settled", "other"]);
    expect(hiveRows(ws).map((r) => r.chatId)).toEqual(["other"]);
    expect(hiveRows(ws, "repo:github.com/me/web")).toEqual([]);
    // Settled, a bug is where any session would be.
    expect(buildSidebar(ws).settled.map((s) => s.id)).toEqual(["settled"]);
  });

  test("an untitled bug is a new bug; the open session can join unless it is one", () => {
    const ws = workspace({ chats: [chat("b"), chat("s"), chat("side", { parentChatId: "s" })], hive: [bug("b", 1)] });
    expect(hiveRows(ws)[0]?.name).toBe("New bug");
    expect(hiveCandidate(ws, "s")).toBe("s");
    expect(hiveCandidate(ws, "b")).toBeUndefined();
    expect(hiveCandidate(ws, "side")).toBeUndefined();
    expect(hiveCandidate(ws, undefined)).toBeUndefined();
  });
});

const WEB = { kind: "project", key: "repo:github.com/me/web" } as const;
const API = { kind: "project", key: "repo:github.com/me/api" } as const;
const repo = (fullName: string): GithubRepo => ({ fullName, cloneUrl: "", defaultBranch: "main", private: true, pushedAt: NOW });

function input(over: { cloud?: boolean; repos?: string[]; offline?: string[] } = {}): PlanInput {
  const ws = workspace({ cloud: over.cloud, offline: over.offline });
  return { projects: ws.projects, deviceById: ws.deviceById, cloud: over.cloud === true, ...(over.repos ? { cloudRepos: over.repos.map(repo) } : {}) };
}

describe("where a new bug lives (plan_new_bug)", () => {
  test("Cloud off: an online computer with the first pick, the others listed", () => {
    const plan = planNewBug(input(), [WEB, API]);
    expect(plan?.home).toEqual({ kind: "device", deviceId: "mac", spaceId: "web-mac" });
    expect(plan?.spaceIds).toEqual(["api-box"]);
    expect(homeLine(input(), plan!)).toBe("It lives on Mara’s Mac. Your other computers reach it while that one is on.");
    expect(planTarget(plan!)).toEqual({ kind: "project", spaceId: "web-mac", checkout: { kind: "current" } });
  });

  test("an online checkout wins over an offline one, and a later pick over none", () => {
    expect(planNewBug(input({ offline: ["mac"] }), [WEB])?.home).toEqual({ kind: "device", deviceId: "box", spaceId: "web-box" });
    expect(planNewBug(input({ offline: ["box"] }), [API])?.home).toEqual({ kind: "device", deviceId: "box", spaceId: "api-box" });
    expect(planNewBug(input(), [])).toBeUndefined();
    // A GitHub repository alone needs Cloud.
    expect(planNewBug(input(), [{ kind: "repo", name: "me/site" }])).toBeUndefined();
  });

  test("Cloud on: the Cloud computer, in the first pick it reaches", () => {
    const cloudOn = input({ cloud: true, repos: ["me/web", "me/site"] });
    const plan = planNewBug(cloudOn, [API, WEB, { kind: "repo", name: "me/site" }]);
    // A checkout already on a Cloud computer runs there.
    expect(plan?.home).toEqual({ kind: "cloud", spaceId: "web-cloud" });
    expect(plan?.spaceIds).toEqual(["api-box"]);
    expect(plan?.githubRepos).toEqual(["me/site"]);
    expect(homeLine(cloudOn, plan!)).toBe("It lives on your Cloud computer, so you reach it from any of your devices.");
    expect(planTarget(plan!)).toEqual({ kind: "cloud", spaceId: "web-cloud" });
    const onRepo = planNewBug(cloudOn, [{ kind: "repo", name: "me/site" }]);
    expect(planTarget(onRepo!)).toEqual({ kind: "cloud", githubRepo: "me/site" });
  });

  test("Cloud on but it reaches none of the picks: a computer, and the line says why", () => {
    const cloudOn = input({ cloud: true, repos: ["me/site"] });
    const plan = planNewBug(cloudOn, [API]);
    expect(plan?.home).toEqual({ kind: "device", deviceId: "box", spaceId: "api-box" });
    expect(homeLine(cloudOn, plan!)).toBe("Cloud can’t reach api, so it lives on build-box. Your other computers reach it while that one is on.");
  });
});

describe("the projects menu", () => {
  test("one row per project with where it is; GitHub rows only with Cloud, uncovered ones", () => {
    const rows = projectRows(input());
    expect(rows.map((r) => [r.name, r.note])).toEqual([
      ["api", "build-box"],
      ["web", "Mara’s Mac, build-box"],
    ]);
    expect(repoRows(input({ repos: ["me/site"] }))).toEqual([]);
    expect(repoRows(input({ cloud: true, repos: ["me/web", "me/site", "Me/API"] })).map((r) => r.name)).toEqual(["me/site"]);
    expect(matching(rows, "WE").map((r) => r.name)).toEqual(["web"]);
  });

  test("an edited bug's row comes back as picks, unknown projects kept", () => {
    const { picks, kept } = picksOf(input(), { spaceIds: ["web-box", "web-mac", "gone"], githubRepos: ["me/site"] });
    expect(picks).toEqual([WEB, { kind: "repo", name: "me/site" }]);
    expect(kept).toEqual(["gone"]);
    // Saved again, a project lists the checkout on the bug's own computer.
    expect(listedFor(input(), picks, "box")).toEqual({ spaceIds: ["web-box"], githubRepos: ["me/site"] });
  });

  test("the trigger says what is picked", () => {
    expect(pickSummary([], true)).toEqual({ text: "Choose a project", placeholder: true });
    expect(pickSummary([], false)).toEqual({ text: "None", placeholder: true });
    expect(pickSummary(["web", "api", "site"], true)).toEqual({ text: "web + 2 more", placeholder: false });
  });
});
