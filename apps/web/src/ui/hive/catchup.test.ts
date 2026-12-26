// What the web's Hive gained to stand level with the desktop: Needs you from the digest
// (needs.rs), where a bug lives and an away row (host_line.rs, away.rs), a paused row
// (paused.rs), Done (done.rs), moving a session into a crew and out (crew.rs), and the crew
// menu (crew_menu.rs). The desktop's own vectors where it has them.
import { describe, expect, test } from "bun:test";
import type { HiveBug, HiveThread } from "../../lib/model/hive";
import type { Chat, Device, Session, SessionPullRequestLink, Space } from "../../lib/model/types";
import { buildWorkspace } from "../../lib/model/view";
import { crewActions, crewChoices, crewLeadOf, crewRow, doneOf, hiveRows, type CrewRow } from "./logic";
import { digestOnly, mergedNeeds } from "./needs";
import { withPaused } from "../../lib/model/hive";
import { awayAndPaused, awayLine, awayOf, hostLine, reachTooltip, waitingFor } from "./where";

const NOW = 1_794_388_443_000;
const MIN = 60_000;

const device = (id: string, name: string, platform = "macos", capabilities: string[] = []): Device => ({ id, name, platform, capabilities, lastSeenAt: NOW });
const space = (id: string, deviceId: string, repo: string): Space => ({ id, deviceId, path: `/src/${repo}`, gitDetected: true, repositoryId: `github.com/me/${repo}`, githubRepo: `me/${repo}`, createdAt: NOW - 1000 });
const chat = (id: string, over: Partial<Chat> = {}): Chat => ({ id, deviceId: "mac", archived: false, createdAt: NOW - 60 * MIN, lastMessageAt: NOW - 5 * MIN, spaceId: "web-mac", ...over });
const session = (chatId: string, status: Session["status"], deviceId = "mac"): Session => ({ chatId, deviceId, status, updatedAt: NOW, startedAt: NOW - MIN, runningSubagents: 0 });
const bug = (sessionId: string, over: Partial<HiveBug> = {}): HiveBug => ({ sessionId, species: "bee", spaceIds: [], githubRepos: [], createdAt: 1, ...over });

function workspace(over: { chats?: Chat[]; sessions?: Session[]; hive?: HiveBug[]; hiveThreads?: HiveThread[]; offline?: string[]; devices?: Device[]; cloudDevices?: string[]; pullRequests?: SessionPullRequestLink[] } = {}) {
  const devices = over.devices ?? [device("mac", "Laptop"), device("studio", "Studio"), device("attic", "Attic"), device("den", "Den"), device("loft", "Loft")];
  const presence = new Map(devices.filter((d) => !(over.offline ?? []).includes(d.id)).map((d) => [d.id, NOW]));
  return buildWorkspace({
    devices,
    spaces: [space("web-mac", "mac", "web")],
    chats: over.chats ?? [],
    sessions: over.sessions ?? [],
    presence,
    hive: over.hive ?? [],
    ...(over.hiveThreads ? { hiveThreads: over.hiveThreads } : {}),
    ...(over.cloudDevices ? { cloudDevices: new Set(over.cloudDevices) } : {}),
    ...(over.pullRequests ? { pullRequests: over.pullRequests } : {}),
    now: NOW,
  });
}

const row = (chatId: string, title: string, status: CrewRow["status"]): CrewRow => ({ chatId, title, status, age: "1m", deviceId: "mac" });

describe("Needs you (needs.rs)", () => {
  test("a line that names a crew session stands for it", () => {
    const crew = [row("w", "Stripe webhook retries", "awaitingInput"), row("t", "Cart totals API", "errored"), row("d", "Cart drawer UI", "working"), row("x", "UI", "awaitingInput")];
    const digest = ["Stripe webhook retries: pick three retries or five", "Approve the cart drawer ui pull request #413", "Name the new bug"];
    const needs = mergedNeeds(digest, crew);
    expect(needs.slice(0, 3)).toEqual([
      { kind: "digest", text: digest[0] as string, choices: [], crew: "w" },
      { kind: "digest", text: digest[1] as string, choices: [], crew: "d" },
      { kind: "digest", text: digest[2] as string, choices: [] },
    ]);
    // The failed one and the short title no line names; the webhook session isn't said twice.
    expect(needs.slice(3).map((n) => (n.kind === "crew" ? n.row.chatId : "digest"))).toEqual(["t", "x"]);
    // The row: the webhook line is the waiting session; the other two add.
    expect(digestOnly(digest, crew)).toBe(2);
    expect(mergedNeeds([], crew.slice(2, 3))).toEqual([]);
  });

  test("a line's answers are its buttons and never name a crew session", () => {
    const crew = [row("w", "Stripe webhook retries", "working"), row("d", "Cart drawer UI", "awaitingInput")];
    const digest = ["Stripe webhook retries: retry three times or page you? [Retry three times | Page me]", "Which goes first? [Cart drawer UI | Checkout totals]"];
    const needs = mergedNeeds(digest, crew);
    expect(needs[0]).toEqual({ kind: "digest", text: "Stripe webhook retries: retry three times or page you?", choices: ["Retry three times", "Page me"], crew: "w" });
    expect(needs[1]).toEqual({ kind: "digest", text: "Which goes first?", choices: ["Cart drawer UI", "Checkout totals"] });
    expect(needs[2]).toMatchObject({ kind: "crew", row: { chatId: "d" } });
    expect(digestOnly(digest, crew)).toBe(2);
  });

  test("a line another conversation listed (H13) carries its id and is never the bug's own to answer", () => {
    const digest = ["Pick Stripe or Adyen [Stripe | Adyen]", "Name the release [v2 | v3]"];
    const needs = mergedNeeds(digest, [], { bug: "b", ids: ["b", "t2"] });
    expect(needs[0]).toEqual({ kind: "digest", text: "Pick Stripe or Adyen", choices: ["Stripe", "Adyen"] });
    expect(needs[1]).toEqual({ kind: "digest", text: "Name the release", choices: ["v2", "v3"], from: "t2" });
    // A list of another length, or none, is all the bug's own (`need_from`).
    expect(mergedNeeds(digest, [], { bug: "b", ids: ["t2"] }).some((n) => n.kind === "digest" && n.from !== undefined)).toBe(false);
    expect(mergedNeeds(digest, [], { bug: "b", ids: undefined }).some((n) => n.kind === "digest" && n.from !== undefined)).toBe(false);
  });
});

describe("the row", () => {
  test("its digest counts, a paused bug says so, and an away computer is named", () => {
    const ws = workspace({
      chats: [chat("lead", { title: "Checkout" }), chat("vat", { parentChatId: "lead", title: "VAT for EU orders" }), chat("keeper", { title: "Docs keeper", lastMessagePreview: "Noted." }), chat("far", { title: "Nightly", deviceId: "studio" })],
      sessions: [session("vat", "awaitingInput")],
      hive: [
        bug("lead", { createdAt: 1, needs: ["VAT for EU orders: per line or per order? [Per line | Per order]", "Approve #418"], needsAt: NOW }),
        bug("keeper", { createdAt: 2, paused: true, held: 3 }),
        bug("far", { createdAt: 3, paused: true, held: 2 }),
      ],
      offline: ["studio"],
    });
    const rows = hiveRows(ws);
    // The VAT line stands for the waiting session; "Approve #418" adds one.
    expect(rows[0]).toMatchObject({ chatId: "lead", status: "awaitingInput", line: { attention: "2 need you" } });
    expect(rows[1]).toMatchObject({ chatId: "keeper", line: { quiet: "Paused · 3 waiting" } });
    expect(rows[1]?.tooltip).toBeUndefined();
    // Paused and away: "Paused", then the away line, without the count.
    expect(rows[2]?.line).toEqual({ quiet: "Paused · Studio is offline" });
    expect(rows[2]?.tooltip).toBe("What you send runs when it’s back, within a day.");
  });
});

describe("where it lives (host_line.rs, away.rs)", () => {
  const crewOn = (...devices: string[]) => devices.map((deviceId) => ({ deviceId }));

  test("its place and where its crew run", () => {
    const ws = workspace();
    expect(hostLine(ws, { id: "b", deviceId: "mac" }, [])).toBe("Lives on Laptop");
    expect(hostLine(ws, { id: "b", deviceId: "mac" }, crewOn("mac", "mac"))).toBe("Lives on Laptop · crew there too");
    expect(hostLine(ws, { id: "b", deviceId: "mac" }, crewOn("studio", "mac"))).toBe("Lives on Laptop · crew on Laptop and Studio");
    expect(hostLine(ws, { id: "b", deviceId: "mac" }, crewOn("studio"))).toBe("Lives on Laptop · crew on Studio");
    expect(hostLine(ws, { id: "b", deviceId: "studio" }, crewOn("mac", "studio"))).toBe("Lives on Studio · crew on Studio and Laptop");
    expect(hostLine(ws, { id: "b", deviceId: "mac" }, crewOn("studio", "attic"))).toBe("Lives on Laptop · crew on Attic and Studio");
    expect(hostLine(ws, { id: "b", deviceId: "mac" }, crewOn("mac", "studio", "attic"))).toBe("Lives on Laptop · crew on Laptop, Attic and Studio");
    expect(hostLine(ws, { id: "b", deviceId: "mac" }, crewOn("mac", "studio", "attic", "den", "loft"))).toBe("Lives on Laptop · crew on Laptop, Attic and 3 more");
    expect(hostLine(ws, { id: "b", deviceId: "gone" }, crewOn("gone"))).toBe("Lives on another computer · offline · crew there too");
  });

  test("a Cloud computer is the Cloud computer until there are several", () => {
    const one = workspace({ devices: [device("mac", "Laptop"), device("cc1", "Halterio Cloud 1", "linux")], cloudDevices: ["cc1"] });
    expect(hostLine(one, { id: "b", deviceId: "cc1" }, crewOn("cc1"))).toBe("Lives on the Cloud computer · crew there too");
    expect(hostLine(one, { id: "b", deviceId: "mac" }, crewOn("cc1"))).toBe("Lives on Laptop · crew on the Cloud computer");
    const two = workspace({ devices: [device("cc1", "Box", "linux"), device("cc2", "Big box", "linux")], cloudDevices: ["cc1", "cc2"] });
    expect(hostLine(two, { id: "b", deviceId: "cc2" }, [])).toBe("Lives on Big box");
  });

  test("a computer that is away says so, and what a send does meanwhile", () => {
    const ws = workspace({
      devices: [device("mac", "Laptop"), device("studio", "studio"), device("paired", "Den", "macos", ["direct-link-host"]), device("cc1", "Box", "linux")],
      cloudDevices: ["cc1"],
      offline: ["studio", "paired", "cc1"],
    });
    expect(awayOf(ws, "mac")).toBeUndefined();
    expect(awayOf(ws, "studio")).toEqual({ away: { kind: "offline", computer: "studio" }, reach: "runsWhenBack" });
    expect(awayOf(ws, "paired")).toEqual({ away: { kind: "offline", computer: "Den" }, reach: "unreachable" });
    expect(awayOf(ws, "gone")).toEqual({ away: { kind: "offline", computer: "another computer" }, reach: "unreachable" });
    expect(awayOf(ws, "cc1")).toEqual({ away: { kind: "asleep", computer: "the Cloud computer" }, reach: "wakesOnSend" });
    expect(hostLine(ws, { id: "b", deviceId: "studio" }, crewOn("mac"))).toBe("Lives on studio · offline · crew on Laptop");
    // No device list yet: no evidence either way.
    expect(awayOf(workspace({ devices: [] }), "studio")).toBeUndefined();
    expect(reachTooltip("wakesOnSend")).toBe("It wakes when you send it a message or a timer is due.");
    expect(reachTooltip("unreachable")).toBe("Messages can’t reach it until it’s back.");
  });

  test("the line keeps what needs you and says what waits (away.rs)", () => {
    const asleep = { kind: "asleep", computer: "the Cloud computer" } as const;
    const line = { attention: "2 need you", quiet: "3 running" };
    const quiet = (message: boolean, reports: number, away: Parameters<typeof awayLine>[1] = asleep) => awayLine(line, away, { message, reports }).quiet;
    expect(awayLine(line, asleep, { message: false, reports: 0 })).toEqual({ attention: "2 need you", quiet: "Asleep on the Cloud computer" });
    expect(quiet(false, 1)).toBe("Asleep on the Cloud computer · 1 report waits");
    expect(quiet(false, 3)).toBe("Asleep on the Cloud computer · 3 reports wait");
    expect(quiet(true, 0)).toBe("Asleep on the Cloud computer · your message waits");
    expect(quiet(true, 2)).toBe("Asleep on the Cloud computer · your message and 2 reports wait");
    const offline = { kind: "offline", computer: "another computer" } as const;
    expect(quiet(true, 0, offline)).toBe("Another computer is offline · your message waits");
    // A question of its own and two more that need you: both stay.
    expect(awayLine({ attention: "Answer its question", quiet: "2 more need you" }, { kind: "offline", computer: "Studio" }, { message: false, reports: 0 })).toEqual({
      attention: "Answer its question",
      quiet: "2 more need you · Studio is offline",
    });
    // …paused as well: "Paused" first, the crew's need kept (paused.rs test).
    const paused = withPaused({ attention: "Answer its question", quiet: "2 more need you" }, 1);
    expect(awayAndPaused(awayLine(paused, { kind: "offline", computer: "Studio" }, { message: false, reports: 0 }))).toEqual({
      attention: "Answer its question",
      quiet: "Paused · 2 more need you · Studio is offline",
    });
  });

  test("reports wait from crew that finished on a computer that is up", () => {
    const ws = workspace({
      chats: [
        chat("b", { deviceId: "studio", lastMessageAt: NOW - 60 * MIN }),
        chat("done-here", { parentChatId: "b", lastMessageAt: NOW - 10 * MIN }),
        chat("done-attic", { parentChatId: "b", deviceId: "attic", lastMessageAt: NOW - 20 * MIN }),
        chat("working", { parentChatId: "b", lastMessageAt: NOW - 5 * MIN }),
        chat("same", { parentChatId: "b", deviceId: "studio", lastMessageAt: NOW - 5 * MIN }),
        chat("old", { parentChatId: "b", lastMessageAt: NOW - 90 * MIN }),
        chat("settled", { parentChatId: "b", archived: true, lastMessageAt: NOW - 5 * MIN }),
      ],
      sessions: [session("working", "working")],
      offline: ["studio"],
    });
    const b = ws.byId.get("b");
    if (!b) throw new Error("no bug");
    expect(waitingFor(ws, b)).toEqual({ message: false, reports: 2 });
  });

  test("a conversation's crew waits too, against its own last message (H13)", () => {
    const thread = (sessionId: string): HiveThread => ({ sessionId, bugId: "b", createdAt: NOW - 120 * MIN });
    const chats = (conversationSettled: boolean) => [
      chat("b", { deviceId: "studio", lastMessageAt: NOW - 60 * MIN }),
      // The bug's conversation, on its computer, spoke after the bug.
      chat("t", { deviceId: "studio", lastMessageAt: NOW - 30 * MIN, archived: conversationSettled }),
      // After the bug's last message, but the conversation spoke since: not counted.
      chat("t-old", { parentChatId: "t", lastMessageAt: NOW - 40 * MIN }),
      // After the conversation's last message: counted.
      chat("t-new", { parentChatId: "t", deviceId: "attic", lastMessageAt: NOW - 10 * MIN }),
      // The bug's own crew still against the bug's.
      chat("b-new", { parentChatId: "b", lastMessageAt: NOW - 40 * MIN }),
    ];
    const live = workspace({ chats: chats(false), hive: [bug("b")], hiveThreads: [thread("t")], offline: ["studio"] });
    const b = live.byId.get("b");
    if (!b) throw new Error("no bug");
    expect(waitingFor(live, b).reports).toBe(2);
    // Settled, the conversation leads no more.
    const settled = workspace({ chats: chats(true), hive: [bug("b")], hiveThreads: [thread("t")], offline: ["studio"] });
    const s = settled.byId.get("b");
    if (!s) throw new Error("no bug");
    expect(waitingFor(settled, s).reports).toBe(1);
  });
});

describe("Done (done.rs)", () => {
  test("settled crew, the newest first, with the report's line and the pull request", () => {
    const pr = (chatId: string, number: number, state: "open" | "merged" | "closed"): SessionPullRequestLink => ({
      chatId,
      url: `https://github.com/me/web/pull/${number}`,
      source: "agent",
      linkedAt: NOW,
      summary: { provider: "github", number, title: "t", url: `https://github.com/me/web/pull/${number}`, state, baseRef: "main", headRef: "x" },
    });
    const ws = workspace({
      chats: [
        chat("lead", { title: "Checkout" }),
        chat("c0upon01-x", { parentChatId: "lead", title: "Coupons", archived: true, lastMessageAt: NOW - 10 * MIN }),
        chat("taxtax01-x", { parentChatId: "lead", title: "Tax", archived: true, lastMessageAt: NOW - 5 * MIN }),
        chat("norep001-x", { parentChatId: "lead", title: "No report", archived: true, lastMessageAt: NOW - 20 * MIN }),
        chat("live", { parentChatId: "lead", title: "Live one" }),
      ],
      hive: [bug("lead")],
      pullRequests: [pr("taxtax01-x", 412, "merged")],
    });
    const files = [
      { name: "reports/coupons-c0upon01.md", bytes: 1, modifiedMs: 1, preview: "# Coupons\n\nIts result: done\nApplied before tax.\nPull request: https://github.com/me/web/pull/409\n" },
      { name: "reports/tax-taxtax01.md", bytes: 1, modifiedMs: 1, preview: "# Tax\n\n- Rounds half up\nPull request: https://github.com/me/web/pull/999\n" },
    ];
    const rows = doneOf(ws, "lead", files);
    expect(rows.map((r) => r.chatId)).toEqual(["taxtax01-x", "c0upon01-x", "norep001-x"]);
    // The session's own pull request comes first.
    expect(rows[0]).toMatchObject({ title: "Tax", line: "Rounds half up", pullRequest: { label: "#412 · merged", url: "https://github.com/me/web/pull/412" }, age: "5m" });
    expect(rows[1]).toMatchObject({ line: "Applied before tax.", pullRequest: { label: "#409" } });
    expect(rows[2]?.line).toBeUndefined();
    expect(rows[2]?.pullRequest).toBeUndefined();
    // Before the listing is read: titles only.
    expect(doneOf(ws, "lead", undefined).every((r) => r.line === undefined)).toBe(true);
  });

  test("a pull request url that isn’t http(s) never becomes a link (W-03)", () => {
    const ws = workspace({
      chats: [chat("lead", { title: "Checkout" }), chat("evil0001-x", { parentChatId: "lead", title: "Evil", archived: true })],
      hive: [bug("lead")],
      pullRequests: [
        {
          chatId: "evil0001-x",
          url: "file:///etc/passwd",
          source: "agent",
          linkedAt: NOW,
          summary: { provider: "github", number: 7, title: "t", url: "file:///etc/passwd", state: "open", baseRef: "main", headRef: "x" },
        },
      ],
    });
    const rows = doneOf(ws, "lead", undefined);
    expect(rows.map((r) => r.chatId)).toEqual(["evil0001-x"]);
    expect(rows[0]?.pullRequest).toBeUndefined();
  });

  test("a conversation’s settled crew is the bug’s, a settled conversation’s too (H13)", () => {
    const ws = workspace({
      chats: [
        chat("lead", { title: "Checkout" }),
        chat("t1", { title: "Morning check" }),
        chat("t2", { title: "Old one", archived: true }),
        chat("other", { title: "Docs" }),
        chat("a", { parentChatId: "t1", title: "From the morning", archived: true, lastMessageAt: NOW - 2 * MIN }),
        chat("b", { parentChatId: "t2", title: "From the old one", archived: true, lastMessageAt: NOW - 3 * MIN }),
        chat("c", { parentChatId: "lead", title: "Own", archived: true, lastMessageAt: NOW - MIN }),
        chat("d", { parentChatId: "other", title: "Not ours", archived: true }),
      ],
      hive: [bug("lead"), bug("other")],
      hiveThreads: [
        { sessionId: "t1", bugId: "lead", createdAt: NOW - 30 * MIN },
        { sessionId: "t2", bugId: "lead", createdAt: NOW - 40 * MIN },
      ],
    });
    expect(doneOf(ws, "lead", undefined).map((r) => r.chatId)).toEqual(["c", "a", "b"]);
    expect(doneOf(ws, "other", undefined).map((r) => r.chatId)).toEqual(["d"]);
  });
});

describe("crews (crew.rs, crew_menu.rs)", () => {
  test("a session of its own can move to any bug; a crew session can leave", () => {
    const ws = workspace({
      chats: [chat("a", { title: "A" }), chat("b", { title: "B" }), chat("s"), chat("side", { parentChatId: "s" }), chat("crew", { parentChatId: "a" }), chat("done", { archived: true })],
      hive: [bug("b", { createdAt: 2, species: "moth" }), bug("a", { createdAt: 1 })],
    });
    expect(crewChoices(ws, "s")).toEqual([
      { chatId: "a", name: "A", species: "bee" },
      { chatId: "b", name: "B", species: "moth" },
    ]);
    expect(crewChoices(ws, "a").map((c) => c.chatId)).toEqual([]);
    expect(crewChoices(ws, "side")).toEqual([]);
    expect(crewChoices(ws, "done")).toEqual([]);
    expect(crewLeadOf(ws, "crew")).toBe("a");
    expect(crewLeadOf(ws, "side")).toBeUndefined();
  });

  test("stop only while it runs or waits", () => {
    expect(crewActions("working")).toEqual(["openBeside", "openAlone", "message", "stop", "release", "settle"]);
    expect(crewActions("awaitingInput")).toContain("stop");
    expect(crewActions("idle")).toEqual(["openBeside", "openAlone", "message", "release", "settle"]);
  });

  test("a crew row knows where it runs", () => {
    const ws = workspace({ chats: [chat("x", { deviceId: "studio" })] });
    const x = ws.byId.get("x");
    if (!x) throw new Error("no session");
    expect(crewRow(x, NOW).deviceId).toBe("studio");
  });
});
