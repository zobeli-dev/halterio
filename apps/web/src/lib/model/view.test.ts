// Cases taken from the Rust tests in crates/proto/src/view.rs (attention_tests,
// project_tests, status tests, tool summary tests) and from the consequences listed in
// specs/registry-and-bff.md §A10.
import { describe, expect, test } from "bun:test";
import type { Chat, Session, Space, ToolCall } from "./types";
import {
  ATTENTION_GROUPS,
  ATTENTION_KEYS,
  NO_ATTENTION_HOLD,
  SESSION_STALE_MS,
  attentionGroup,
  attentionGroupFromKey,
  attentionRank,
  buildSidebar,
  buildWorkspace,
  byRecency,
  chatTitle,
  cloudSetupStep,
  defaultReasoning,
  devicePresence,
  displayStatus,
  formatTimeAgo,
  groupOf,
  hasUnseenActivity,
  nativeDisplayStatus,
  projectColorIndex,
  projectKey,
  relativeTimeLabel,
  representativeSpace,
  rowBranch,
  sideChatRollupLabel,
  sideChatRollupParts,
  type SideChatRollup,
  runningSubagents,
  sessionStale,
  shownPullRequest,
  singleLine,
  snoozeHides,
  spaceDisplayName,
  splitAttachmentTrailer,
  attachedPlaceholder,
  attachmentFits,
  isImagePath,
  MAX_ATTACHMENT_BYTES,
  statusLabel,
  toMs,
  toolChipContent,
  toolGroupSummary,
  updateAttentionHold,
  withAttachments,
} from "./view";

const NOW = 1_794_388_443_000;

const chat = (over: Partial<Chat> = {}): Chat => ({
  id: "chat",
  deviceId: "dev",
  archived: false,
  createdAt: NOW,
  lastMessageAt: NOW,
  ...over,
});

const running = (subagents: number, updatedAt: number): Session => ({
  chatId: "chat",
  deviceId: "dev",
  status: "working",
  updatedAt,
  runningSubagents: subagents,
});

const space = (id: string, deviceId: string, repositoryId: string | undefined, minutes: number): Space => ({
  id,
  deviceId,
  path: `/src/${id}`,
  gitDetected: true,
  repositoryId,
  createdAt: NOW + minutes * 60_000,
});

describe("attention groups (attention_tests)", () => {
  test("statuses fall into three groups", () => {
    expect(groupOf("awaitingInput")).toBe(0);
    expect(groupOf("errored")).toBe(0);
    expect(groupOf("completed")).toBe(0);
    expect(groupOf("working")).toBe(1);
    expect(groupOf("idle")).toBe(2);
  });

  test("an open row waits to calm down but lifts at once", () => {
    expect(attentionGroup("idle", 0)).toBe(0);
    expect(attentionGroup("awaitingInput", 2)).toBe(0);
    expect(attentionGroup("idle", undefined)).toBe(2);
  });

  test("keys round trip", () => {
    for (const g of ATTENTION_GROUPS) expect(attentionGroupFromKey(ATTENTION_KEYS[g])).toBe(g);
    expect(attentionGroupFromKey("nope")).toBeUndefined();
  });

  test("the hold follows the selected row", () => {
    // Opened while drawn under Needs you; it then turns idle (marked seen): held in place.
    const prev = { lastDrawn: new Map([["a", 0 as const]]) };
    const held = updateAttentionHold(prev, { chatId: "a", current: 2 });
    expect(held.held).toBe(0);
    expect(attentionGroup("idle", held.held)).toBe(0);
    // Still selected: min(held, current).
    expect(updateAttentionHold(held, { chatId: "a", current: 1 }).held).toBe(0);
    // Nothing selected: cleared.
    expect(updateAttentionHold(held, undefined).held).toBeUndefined();
    // A row never drawn before starts at its current group.
    expect(updateAttentionHold(NO_ATTENTION_HOLD, { chatId: "b", current: 2 }).held).toBe(2);
  });

  test("attention rank", () => {
    expect(attentionRank("awaitingInput")).toBeLessThan(attentionRank("errored"));
    expect(attentionRank("errored")).toBeLessThan(attentionRank("working"));
    expect(attentionRank("working")).toBeLessThan(attentionRank("completed"));
    expect(attentionRank("completed")).toBeLessThan(attentionRank("idle"));
  });
});

describe("projects (project_tests)", () => {
  test("spaces sharing a repository are one project led by the oldest", () => {
    const spaces = [
      space("laptop", "mac", "github.com/o/r", 2),
      space("server", "vps", "github.com/o/r", 1),
      space("notes", "mac", undefined, 0),
    ] as const;
    expect(projectKey(spaces[0])).toBe("repo:github.com/o/r");
    expect(projectKey(spaces[0])).toBe(projectKey(spaces[1]));
    expect(projectKey(spaces[2])).toBe("notes");
    expect(representativeSpace(spaces, spaces[0]).id).toBe("server");
    expect(representativeSpace(spaces, spaces[1]).id).toBe("server");
    expect(representativeSpace(spaces, spaces[2]).id).toBe("notes");
  });

  test("display name: rename, else the last path segment", () => {
    expect(spaceDisplayName({ name: "Web", path: "/a/b" })).toBe("Web");
    expect(spaceDisplayName({ name: " ", path: "/a/b/" })).toBe("b");
    expect(spaceDisplayName({ path: "C:\\src\\app\\" })).toBe("app");
    expect(spaceDisplayName({ path: "/" })).toBe("/");
  });

  test("colour index is FNV-1a of the path, modulo 8", () => {
    // FNV-1a 32 of "home" = 0x7bd0d5c9... computed here independently.
    let h = 2166136261;
    for (const b of new TextEncoder().encode("home")) h = Math.imul(h ^ b, 16777619) >>> 0;
    expect(projectColorIndex(undefined)).toBe(h % 8);
    expect(projectColorIndex("/src/a")).toBeGreaterThanOrEqual(0);
    expect(projectColorIndex("/src/a")).toBeLessThan(8);
  });
});

describe("status", () => {
  test("running subagents count only while the session row is fresh", () => {
    expect(runningSubagents(running(3, NOW - 10_000), NOW)).toBe(3);
    expect(runningSubagents(running(3, NOW - (SESSION_STALE_MS + 1)), NOW)).toBe(0);
    expect(runningSubagents(undefined, NOW)).toBe(0);
    // `<=` here, `>` in sessionStale: exactly 45 s is fresh for both.
    expect(runningSubagents(running(3, NOW - SESSION_STALE_MS), NOW)).toBe(3);
    expect(sessionStale(running(0, NOW - SESSION_STALE_MS), NOW)).toBe(false);
  });

  test("native and terminal activity share attention and seen rules", () => {
    const c = chat();
    const s = running(0, NOW);
    expect(displayStatus(c, s, NOW)).toBe("working");

    s.terminalActivity = {
      terminalId: "pty",
      updatedAt: NOW,
      report: { id: "child", state: "blocked", kind: "question", message: "Which branch?" },
    };
    expect(displayStatus(c, s, NOW)).toBe("awaitingInput");

    const later = NOW + SESSION_STALE_MS + 1;
    expect(displayStatus(c, s, later)).toBe("idle");
    expect(sessionStale(s, later)).toBe(true);

    s.terminalActivity = undefined;
    s.status = "idle";
    s.lastTurnOutcome = { status: "interrupted", finishedAt: NOW };
    expect(displayStatus(c, s, NOW)).toBe("idle");

    s.lastTurnOutcome = { status: "completed", finishedAt: NOW };
    expect(displayStatus(c, s, NOW)).toBe("completed");

    c.lastSeenAt = NOW;
    expect(displayStatus(c, s, NOW)).toBe("idle");

    s.terminalActivity = { terminalId: "pty", updatedAt: later, report: { id: "", state: "done" } };
    expect(hasUnseenActivity(c, s)).toBe(true);
    expect(displayStatus(c, s, later)).toBe("completed");

    s.terminalActivity.report.state = "error";
    expect(displayStatus(c, s, later)).toBe("errored");

    c.lastSeenAt = later;
    expect(hasUnseenActivity(c, s)).toBe(false);
    expect(displayStatus(c, s, later)).toBe("idle");

    s.terminalActivity.report.state = "blocked";
    s.updatedAt = later;
    expect(displayStatus(c, s, later)).toBe("awaitingInput");
    // The native run is idle: Stop and steer stay off for terminal work.
    expect(nativeDisplayStatus(c, s, later)).toBe("idle");
  });

  test("consequences of the indicator rules", () => {
    // A stale working row reads idle, never Done, even if unseen.
    expect(displayStatus(chat(), running(0, NOW - 60_000), NOW)).toBe("idle");
    // Errored reads Failed only while unseen.
    const errored: Session = { ...running(0, NOW), status: "errored" };
    expect(displayStatus(chat(), errored, NOW)).toBe("errored");
    expect(displayStatus(chat({ lastSeenAt: NOW }), errored, NOW)).toBe("idle");
    // With no session row, an unseen chat reads Done.
    expect(displayStatus(chat(), undefined, NOW)).toBe("completed");
    expect(displayStatus(chat({ lastMessageAt: undefined }), undefined, NOW)).toBe("idle");
    // Errored does not go stale.
    expect(displayStatus(chat(), { ...errored, updatedAt: 0 }, NOW)).toBe("errored");
  });

  test("labels", () => {
    expect(statusLabel("working")).toBe("Running");
    expect(statusLabel("awaitingInput")).toBe("Needs you");
    expect(statusLabel("errored")).toBe("Failed");
    expect(statusLabel("completed")).toBe("Done");
    expect(statusLabel("idle")).toBeUndefined();
    expect(statusLabel("working", "queued")).toBe("Queued");
    expect(statusLabel("idle", "failed")).toBe("Failed");
  });

  test("snooze hides until it expires or the session asks", () => {
    expect(snoozeHides(NOW + 1, "idle", NOW)).toBe(true);
    expect(snoozeHides(NOW + 1, "working", NOW)).toBe(true);
    expect(snoozeHides(NOW + 1, "awaitingInput", NOW)).toBe(false);
    expect(snoozeHides(NOW, "idle", NOW)).toBe(false);
    expect(snoozeHides(undefined, "idle", NOW)).toBe(false);
  });
});

describe("tool chips and summaries", () => {
  const step = (cloudSetup: string, name: string): ToolCall => ({
    kind: "unknown",
    name,
    input: { cloudSetup, command: "git clone x" },
  });

  test("cloud setup steps read as what happened to the machine", () => {
    const start = step("start", "Started a machine");
    const clone = step("clone", "Cloned acme/app");
    expect(cloudSetupStep(clone)).toBe("clone");
    expect(toolChipContent(clone)).toEqual(["Cloud", "Cloned acme/app"]);
    expect(toolGroupSummary([[start, false], [clone, false]])).toBe("Set up the Cloud machine");
    expect(toolGroupSummary([[step("wake", "Woke the machine"), false]])).toBe("Woke the Cloud machine");
    expect(toolGroupSummary([[start, false], [clone, true]])).toBe("Set up the Cloud machine · 1 failed");
    // Mixed with ordinary tools: the ordinary summary.
    expect(toolGroupSummary([[clone, false], [{ kind: "exec", command: "ls" }, false]])).toBe(
      "Ran 1 command · called 1 tool",
    );
    expect(cloudSetupStep({ kind: "unknown", name: "x", input: { a: 1 } })).toBeUndefined();
  });

  test("summary segments, in order", () => {
    const edit = (path: string): ToolCall => ({ kind: "editFile", path });
    const exec: ToolCall = { kind: "exec", command: "cargo test" };
    // Three exec, two edits of the same path, one failing.
    expect(toolGroupSummary([[exec, false], [exec, true], [exec, false], [edit("a.rs"), false], [edit("a.rs"), false]])).toBe(
      "Ran 3 commands · edited 1 file · 1 failed",
    );
    expect(
      toolGroupSummary([
        [{ kind: "readFile", path: "a" }, false],
        [{ kind: "readFile", path: "b" }, false],
        [{ kind: "search", pattern: "x" }, false],
        [{ kind: "glob", pattern: "*.rs" }, false],
        [{ kind: "webSearch", query: "q" }, false],
        [{ kind: "webFetch", url: "https://x" }, false],
        [{ kind: "todo", items: [] }, false],
        [{ kind: "mcp", server: "s", tool: "t" }, false],
        [{ kind: "applyPatch" }, false],
        [{ kind: "writeFile", path: "c" }, false],
      ]),
    ).toBe("Edited 2 files · read 2 files · searched 3 times · fetched 1 page · updated todos · called 1 tool");
    expect(toolGroupSummary([])).toBe("0 tools");
  });

  test("chip content", () => {
    expect(toolChipContent({ kind: "exec", command: "cargo  test\n -p rpc" })).toEqual(["Run", "cargo test -p rpc"]);
    expect(toolChipContent({ kind: "applyPatch" })).toEqual(["Patch", "workspace"]);
    expect(toolChipContent({ kind: "search", pattern: "foo", path: "src" })).toEqual(["Search", "foo in src"]);
    expect(toolChipContent({ kind: "todo", items: [{ text: "a", done: true }, { text: "b", done: false }] })).toEqual([
      "Todo",
      "1/2 done",
    ]);
    expect(toolChipContent({ kind: "mcp", server: "linear", tool: "get_issue" })).toEqual(["MCP", "linear · get_issue"]);
    expect(toolChipContent({ kind: "unknown", name: "Agent: Explore the relay" })).toEqual(["Agent", "Explore the relay"]);
    expect(toolChipContent({ kind: "unknown", name: "Agent" })).toEqual(["Agent", ""]);
    expect(toolChipContent({ kind: "unknown", name: "NotebookEdit" })).toEqual(["Tool", "NotebookEdit"]);
    expect(singleLine("  a \n b\t c ")).toBe("a b c");
  });
});

describe("strings", () => {
  test("relative time", () => {
    expect(relativeTimeLabel(NOW - 59_000, NOW)).toBe("now");
    expect(relativeTimeLabel(NOW - 60_000, NOW)).toBe("1m");
    expect(relativeTimeLabel(NOW - 3_600_000, NOW)).toBe("1h");
    expect(relativeTimeLabel(NOW - 86_400_000 * 9, NOW)).toBe("9d");
    expect(relativeTimeLabel(NOW + 5_000, NOW)).toBe("now");
    const day = 86_400_000;
    expect(formatTimeAgo(NOW - 6 * day, NOW)).toBe("6d");
    expect(formatTimeAgo(NOW - 7 * day, NOW)).toBe("1w");
    expect(formatTimeAgo(NOW - 34 * day, NOW)).toBe("4w");
    expect(formatTimeAgo(NOW - 35 * day, NOW)).toBe("1mo");
    expect(formatTimeAgo(NOW - 359 * day, NOW)).toBe("11mo");
    expect(formatTimeAgo(NOW - 400 * day, NOW)).toBe("1y");
  });

  test("titles, branches, timestamps", () => {
    expect(chatTitle({})).toBe("New session");
    expect(chatTitle({ title: "  " })).toBe("New session");
    expect(chatTitle({ title: "Fix it" })).toBe("Fix it");
    expect(rowBranch({ branch: "main" })).toBe("main");
    expect(rowBranch({ branch: " " })).toBeUndefined();
    expect(
      rowBranch({ branch: "main", sourceContext: { checkoutId: "c", repoRoot: "/r", cwd: "/r", branch: "feat", observedAt: 0 } }),
    ).toBe("feat");
    expect(toMs("2026-11-11T09:14:03Z")).toBe(Date.UTC(2026, 10, 11, 9, 14, 3));
    expect(toMs(5)).toBe(5);
    expect(toMs(null)).toBeUndefined();
    expect(toMs("nope")).toBeUndefined();
  });

  test("reasoning default", () => {
    expect(defaultReasoning(["low", "medium", "high"])).toBe("high");
    expect(defaultReasoning(["low", "medium"])).toBe("medium");
    expect(defaultReasoning(["minimal", "low"])).toBe("minimal");
    expect(defaultReasoning([])).toBeNull();
    expect(defaultReasoning(["low", "high"], "low")).toBe("low");
    expect(defaultReasoning(["low", "high"], "max")).toBe("high");
  });

  test("attachment trailer round trips", () => {
    const text = withAttachments("Look", ["/u/a.png", "/u/b.png"]);
    expect(text).toBe("Look\n\nAttached images (local files — open them to view):\n- /u/a.png\n- /u/b.png");
    expect(splitAttachmentTrailer(text)).toEqual({ text: "Look", paths: ["/u/a.png", "/u/b.png"] });
    expect(withAttachments("", ["/u/a.png"]).startsWith("See the attached image(s).")).toBe(true);
    expect(withAttachments("", ["/u/a.pdf"]).startsWith("See the attached file(s).")).toBe(true);
    expect(splitAttachmentTrailer("plain")).toEqual({ text: "plain", paths: [] });
  });

  test("any file rides the same trailer the engine and the desktop parse", () => {
    const text = withAttachments("Read these", ["/u/1a2b3c4d-notes.md", "/u/5e6f7a8b-shot.png"]);
    expect(text).toBe("Read these\n\nAttached images (local files — open them to view):\n- /u/1a2b3c4d-notes.md\n- /u/5e6f7a8b-shot.png");
    expect(splitAttachmentTrailer(text).paths).toEqual(["/u/1a2b3c4d-notes.md", "/u/5e6f7a8b-shot.png"]);
    expect(withAttachments("", ["/u/a.png", "/u/b.pdf"]).startsWith("See the attached file(s).")).toBe(true);
    expect(attachedPlaceholder(["/u/a.png"])).toBe("See the attached image(s).");
    expect(attachedPlaceholder(["/u/a.log"])).toBe("See the attached file(s).");
    expect(isImagePath("/u/a.JPG")).toBe(true);
    expect(isImagePath("/u/a.svg")).toBe(false);
    expect(isImagePath("/u/notes.md")).toBe(false);
  });

  test("the upload cap matches the engine's base64 check", () => {
    expect(MAX_ATTACHMENT_BYTES).toBe(32 * 1024 * 1024);
    // uploads.rs: (base64 length) * 3 / 4 > MAX_BYTES refuses.
    const engineAccepts = (size: number) => (Math.ceil(size / 3) * 4 * 3) / 4 <= MAX_ATTACHMENT_BYTES;
    for (const size of [1, 2, 3, MAX_ATTACHMENT_BYTES - 3, MAX_ATTACHMENT_BYTES - 2, MAX_ATTACHMENT_BYTES - 1, MAX_ATTACHMENT_BYTES, MAX_ATTACHMENT_BYTES + 1]) {
      expect(attachmentFits(size)).toBe(engineAccepts(size));
    }
    expect(attachmentFits(MAX_ATTACHMENT_BYTES - 2)).toBe(true);
    expect(attachmentFits(MAX_ATTACHMENT_BYTES)).toBe(false);
  });
});

describe("presence", () => {
  const mac = { id: "mac-1", platform: "macos" };
  const cloud = { id: "cloud-9", platform: "cloud" };
  test("fresh beat is online; a stopped Cloud machine is asleep", () => {
    expect(devicePresence(mac, NOW - 44_999, NOW)).toBe("online");
    expect(devicePresence(mac, NOW - 45_000, NOW)).toBe("offline");
    expect(devicePresence(mac, undefined, NOW)).toBe("offline");
    expect(devicePresence(mac, undefined, NOW, { warm: false })).toBe("unknown");
    expect(devicePresence(cloud, undefined, NOW)).toBe("asleep");
    expect(devicePresence(mac, undefined, NOW, { reachable: true })).toBe("online");
    expect(devicePresence(mac, NOW, NOW, { reachable: false })).toBe("offline");
  });
});

describe("workspace and sidebar", () => {
  const devices = [
    { id: "mac", name: "Studio", platform: "macos", capabilities: [] },
    { id: "phone", name: "Phone", platform: "ios", capabilities: [] },
    { id: "cloud-s1", name: "", platform: "cloud", capabilities: ["cloud-session"] },
  ];
  const spaces = [space("sp1", "mac", undefined, 0)];
  const mk = (id: string, minutesAgo: number, over: Partial<Chat> = {}): Chat =>
    chat({ id, deviceId: "mac", spaceId: "sp1", createdAt: NOW - 3_600_000, lastMessageAt: NOW - minutesAgo * 60_000, lastSeenAt: NOW, ...over });
  const chats = [
    mk("a", 1),
    mk("b", 2, { lastSeenAt: undefined }),
    mk("c", 3),
    mk("side", 0, { parentChatId: "c" }),
    mk("gone", 4, { spaceId: "missing" }),
    mk("old", 5, { archived: true }),
    mk("zz", 6),
    mk("free", 7, { spaceId: undefined }),
  ];
  const sessions: Session[] = [
    { ...running(2, NOW), chatId: "a" },
    { ...running(0, NOW), chatId: "side", status: "awaitingInput" },
  ];
  const ws = buildWorkspace({
    devices,
    spaces,
    chats,
    sessions,
    presence: new Map([["mac", NOW]]),
    snoozes: new Map([["zz", NOW + 60_000]]),
    pinnedIds: ["c"],
    preferences: { pinsReady: true },
    pullRequests: [
      { chatId: "a", url: "u1", source: "agent", linkedAt: 1, summary: { provider: "github", number: 1, title: "t", url: "u1", state: "merged", baseRef: "main", headRef: "x" } },
      { chatId: "a", url: "u2", source: "created", linkedAt: 0, summary: { provider: "github", number: 2, title: "t", url: "u2", state: "open", baseRef: "main", headRef: "x" } },
      { chatId: "a", url: "u3", source: "dismissed", linkedAt: 9 },
    ],
    now: NOW,
  });

  test("devices: hosts first, no per-session Cloud machines", () => {
    expect(ws.devices.map((d) => d.id)).toEqual(["mac", "phone"]);
    expect(ws.devices[0]?.presence).toBe("online");
    expect(ws.deviceById.get("cloud-s1")?.name).toBe("Cloud");
  });

  test("session views", () => {
    const a = ws.byId.get("a");
    expect(a?.indicator).toBe("working");
    expect(a?.runningSubagents).toBe(2);
    expect(a?.pullRequest?.number).toBe(2); // open beats merged, dismissed is hidden
    expect(ws.byId.get("b")?.indicator).toBe("completed");
    expect(ws.byId.get("b")?.statusLabel).toBe("Done");
    const c = ws.byId.get("c");
    expect(c?.indicator).toBe("idle");
    expect(c?.groupIndicator).toBe("awaitingInput"); // escalated by its side chat
    expect(c?.sideChats).toEqual({ total: 1, needsYou: 1, running: 0, childIds: ["side"] });
    expect(ws.byId.get("free")?.projectName).toBe("No project");
    expect(ws.byId.get("free")?.projectKey).toBe("home:mac");
    expect(ws.byId.get("gone")?.active).toBe(false);
    expect(ws.projects[0]?.sessionCount).toBe(4);
    expect(ws.projects[0]?.indicator).toBe("working");
  });

  test("side chat rollup: direct side chats count, what needs you counts at any depth; compact shows only that", () => {
    const tree = buildWorkspace({
      devices,
      spaces,
      chats: [mk("p", 1), mk("s1", 1, { parentChatId: "p" }), mk("s2", 1, { parentChatId: "p" }), mk("s1a", 1, { parentChatId: "s1" }), mk("s3", 1, { parentChatId: "p", archived: true })],
      sessions: [{ ...running(0, NOW), chatId: "s1a", status: "awaitingInput" }],
      presence: new Map([["mac", NOW]]),
      now: NOW,
    });
    const r = tree.byId.get("p")?.sideChats;
    expect(r).toMatchObject({ total: 2, needsYou: 1 });
    expect(sideChatRollupLabel(r as SideChatRollup)).toBe("2 side · 1 needs you");
    expect(sideChatRollupParts(r as SideChatRollup, false)).toEqual({ side: "2 side", needsYou: "1 needs you" });
    expect(sideChatRollupParts(r as SideChatRollup, true)).toEqual({ needsYou: "1 needs you" });
    const calm = { total: 3, needsYou: 0, running: 0, childIds: [] };
    expect(sideChatRollupParts(calm, false)).toEqual({ side: "3 side", needsYou: undefined });
    // The desktop shows no rollup on a compact row with nothing waiting.
    expect(sideChatRollupParts(calm, true)).toEqual({ needsYou: undefined });
    expect(sideChatRollupParts({ ...calm, total: 0 }, true)).toBeUndefined();
  });

  test("pending send overlays working", () => {
    const sent = buildWorkspace({ devices, spaces, chats, sessions: [], sends: new Map([["c", "pending"]]), now: NOW });
    expect(sent.byId.get("c")?.indicator).toBe("working");
    expect(sent.byId.get("c")?.nativeIndicator).toBe("working");
  });

  test("one list: pinned, then the rest by recency; side chats, orphans, snoozed and settled are out", () => {
    const m = buildSidebar(ws);
    expect(m.pinned.map((s) => s.id)).toEqual(["c"]);
    expect(m.groups.map((g) => g.key)).toEqual(["all"]);
    expect(m.groups[0]?.sessions.map((s) => s.id)).toEqual(["a", "b", "free"]);
    expect(m.snoozed.map((s) => s.id)).toEqual(["zz"]);
    expect(m.settled.map((s) => s.id)).toEqual(["old"]);
    expect(m.empty).toBe(false);
  });

  test("by attention: Needs you, Running, Recent; the open row is held", () => {
    const m = buildSidebar(ws, { organize: "attention" });
    expect(m.groups.map((g) => g.label)).toEqual(["Needs you", "Running", "Recent"]);
    expect(m.groups.map((g) => g.sessions.map((s) => s.id))).toEqual([["b"], ["a"], ["free"]]);
    const hold = updateAttentionHold({ lastDrawn: m.drawn }, { chatId: "b", current: 2 });
    const seen = buildWorkspace({
      devices, spaces, sessions, now: NOW,
      chats: chats.map((x) => (x.id === "b" ? { ...x, lastSeenAt: NOW } : x)),
    });
    const held = buildSidebar(seen, { organize: "attention", hold });
    expect(held.groups[0]?.sessions.map((s) => s.id)).toContain("b");
    // Without the hold it drops to Recent (c stays under Needs you through its side chat).
    const free = buildSidebar(seen, { organize: "attention" });
    expect(free.groups[0]?.sessions.map((s) => s.id)).toEqual(["c"]);
    expect(free.groups[2]?.sessions.map((s) => s.id)).toContain("b");
  });

  test("by project and by device", () => {
    const p = buildSidebar(ws, { organize: "project" });
    expect(p.groups.map((g) => [g.label, g.sessions.length])).toEqual([["sp1", 2], ["No project", 1]]);
    const d = buildSidebar(ws, { organize: "device" });
    expect(d.groups.map((g) => g.label)).toEqual(["Studio"]);
    expect(buildSidebar(ws, { projectKey: "home:mac" }).groups[0]?.sessions.map((s) => s.id)).toEqual(["free"]);
  });

  test("recency ties break on id", () => {
    expect([mk("b", 1), mk("a", 1)].sort(byRecency).map((c) => c.id)).toEqual(["a", "b"]);
  });

  test("the link a row shows", () => {
    expect(shownPullRequest([])).toBeUndefined();
    expect(shownPullRequest([{ chatId: "a", url: "x", source: "dismissed", linkedAt: 1 }])).toBeUndefined();
  });
});

// ───────────── rules added with the contract review (view.rs, projectless.rs, cloud.rs) ─────────────
import type { CloudComputer, RepoRef } from "./types";
import {
  bySidebarOrder,
  chatLocation,
  checkoutLabel,
  checkoutPlan,
  cloudComputerCanUpdate,
  cloudComputerUse,
  cloudRepositoryId,
  isProjectlessCwd,
  projectLabel,
  releaseOrder,
  scratchCwd,
} from "./view";

describe("checkout (checkout_tests)", () => {
  const plain = (name: string): RepoRef => ({ name, current: false });
  const materialized = (name: string, path: string): RepoRef => ({ name, current: false, worktreePath: path });

  test("local resolves by whether the ref has a worktree", () => {
    expect(checkoutPlan("local", plain("main"))).toEqual({ kind: "current", branch: "main" });
    expect(checkoutPlan("local", materialized("feat", "/wt/feat"))).toEqual({ kind: "existingWorktree", path: "/wt/feat", branch: "feat" });
    expect(checkoutPlan("local", undefined)).toEqual({ kind: "current", branch: undefined });
  });

  test("new worktree carries its base and tolerates none", () => {
    expect(checkoutPlan("newWorktree", plain("main"))).toEqual({ kind: "newWorktree", base: "main" });
    expect(checkoutPlan("newWorktree", undefined)).toEqual({ kind: "newWorktree", base: undefined });
    // A ref that already has a worktree is still only the base of a new one.
    expect(checkoutPlan("newWorktree", materialized("feat", "/wt/feat"))).toEqual({ kind: "newWorktree", base: "feat" });
  });

  test("labels say which outcome you will get", () => {
    expect(checkoutLabel("local", plain("main"))).toBe("Current checkout");
    expect(checkoutLabel("local", materialized("f", "/wt/f"))).toBe("Current worktree");
    expect(checkoutLabel("local", undefined)).toBe("Current checkout");
    expect(checkoutLabel("newWorktree", plain("main"))).toBe("New worktree");
    expect(checkoutLabel("cloud", undefined)).toBe("Cloud");
  });
});

describe("sessions without a project (projectless.rs)", () => {
  const at = (date: string) => Date.parse(`${date}T12:00:00Z`);

  test("the scratch cwd names the folder by date and id tail", () => {
    expect(scratchCwd("9f1c2a3b-4d5e-4f60-8a7b-1c2d3e4f5a6b", at("2026-10-11"))).toBe("~/.halterio/scratch/2026-10-11-3e4f5a6b");
    expect(scratchCwd("Ab-1", at("2026-01-02"))).toBe("~/.halterio/scratch/2026-01-02-ab1");
    expect(scratchCwd("--", at("2026-01-02"))).toBe("~/.halterio/scratch/2026-01-02");
    // The date is UTC, whatever the browser's zone.
    expect(scratchCwd("abc", Date.parse("2026-01-02T23:59:59Z"))).toBe("~/.halterio/scratch/2026-01-02-abc");
    // A host that predates scratch folders runs in its home.
    expect(scratchCwd("abc", at("2026-01-02"), { capabilities: [] })).toBe("~");
    expect(scratchCwd("abc", at("2026-01-02"), { capabilities: ["projectless-scratch-v1"] })).toBe("~/.halterio/scratch/2026-01-02-abc");
  });

  test("projectless cwds", () => {
    for (const cwd of ["~", "~/", "", " ~ ", "~/.halterio/scratch/2026-10-11-3e4f5a6b"]) expect(isProjectlessCwd(cwd)).toBe(true);
    expect(isProjectlessCwd(undefined)).toBe(true);
    for (const cwd of ["/Users/me/src/app", "~/.halterio/scratch", "~/.halterio/scratch/", "~/.halterio/scratch/a/b", "~/.halterio/scratch/a\\b", "~/src"]) {
      expect(isProjectlessCwd(cwd)).toBe(false);
    }
  });

  test("project label and the row's location (project_label, chat_location)", () => {
    expect(projectLabel(undefined)).toBe("No project");
    expect(projectLabel("  ")).toBe("No project");
    expect(projectLabel("~")).toBe("No project");
    expect(projectLabel("~/.halterio/scratch/2026-10-11-3e4f5a6b")).toBe("No project");
    expect(projectLabel("/Users/me/src/halterio/")).toBe("halterio");
    expect(projectLabel("C:\\src\\app\\")).toBe("app");
    expect(projectLabel("/")).toBe("/");

    expect(chatLocation({ cwd: "/src/app", branch: "main" })).toBe("app · main");
    expect(chatLocation({ cwd: "/src/app", branch: "  " })).toBe("app");
    expect(chatLocation({ cwd: "/src/app" })).toBe("app");
    expect(chatLocation({ cwd: "~/.halterio/scratch/2026-10-11-3e4f5a6b", branch: "main" })).toBe("main");
    expect(chatLocation({ cwd: "~" })).toBeUndefined();
    expect(chatLocation({})).toBeUndefined();
  });
});

describe("more project and order rules", () => {
  test("a cloud project takes the identity of a clone of its repository", () => {
    const github = (s: Space, repo: string): Space => ({ ...s, githubRepo: repo });
    expect(cloudRepositoryId([], "Acme/App")).toBe("github.com/acme/app");
    const spaces = [
      github(space("shallow", "vps", "github.com/acme/app", 0), "acme/app"),
      github(space("full", "mac", "commit:abc", 1), "Acme/App"),
      github(space("sub", "mac", "commit:abc:web", 0), "acme/app"),
      github(space("cloud", "cloud-1", "github.com/acme/app", 0), "acme/app"),
      github(space("other", "mac", "commit:def", 0), "acme/other"),
    ];
    // A full clone's commit identity wins over a shallow clone's remote form; a folder
    // inside the repository and Cloud's own rows don't count.
    expect(cloudRepositoryId(spaces, "acme/app")).toBe("commit:abc");
    expect(cloudRepositoryId(spaces.slice(0, 1), "acme/app")).toBe("github.com/acme/app");
  });

  test("sidebar order: recency, then creation, then id (sort_chats)", () => {
    const a = chat({ id: "a", lastMessageAt: undefined, createdAt: NOW });
    const b = chat({ id: "b", lastMessageAt: NOW, createdAt: NOW - 10 });
    const c = chat({ id: "c", lastMessageAt: NOW, createdAt: NOW - 5 });
    const d = chat({ id: "d", lastMessageAt: NOW + 1, createdAt: 0 });
    // a, b and c share a sort key; the newer creation leads, then the id.
    expect([b, a, c, d].sort(bySidebarOrder).map((x) => x.id)).toEqual(["d", "a", "c", "b"]);
    const tie = chat({ id: "0", lastMessageAt: undefined, createdAt: NOW });
    expect([a, tie].sort(bySidebarOrder).map((x) => x.id)).toEqual(["0", "a"]);
  });

  test("a stale awaiting-input row reads idle, and stale native work is not stoppable", () => {
    const stale = NOW - SESSION_STALE_MS - 1;
    const waiting: Session = { chatId: "chat", deviceId: "dev", status: "awaitingInput", updatedAt: stale, runningSubagents: 0 };
    expect(displayStatus(chat({ lastSeenAt: NOW }), waiting, NOW)).toBe("idle");
    expect(nativeDisplayStatus(chat({ lastSeenAt: NOW }), waiting, NOW)).toBe("idle");
    // Exactly at the limit it is still live (the rule is strictly greater).
    const edge = { ...waiting, updatedAt: NOW - SESSION_STALE_MS };
    expect(displayStatus(chat(), edge, NOW)).toBe("awaitingInput");
    // An errored row does not expire: unseen it still reads Failed.
    const failed: Session = { chatId: "chat", deviceId: "dev", status: "errored", updatedAt: 0, runningSubagents: 0 };
    expect(displayStatus(chat({ lastSeenAt: undefined }), failed, NOW)).toBe("errored");
    // A terminal that is working does not make the native run stoppable.
    const terminal: Session = { chatId: "chat", deviceId: "dev", status: "idle", updatedAt: NOW, runningSubagents: 0, terminalActivity: { terminalId: "t", updatedAt: NOW, report: { id: "p", state: "working" } } };
    expect(displayStatus(chat({ lastSeenAt: NOW }), terminal, NOW)).toBe("working");
    expect(nativeDisplayStatus(chat({ lastSeenAt: NOW }), terminal, NOW)).toBe("idle");
  });
});

describe("Cloud computers", () => {
  const computer = (over: Partial<CloudComputer>): CloudComputer => ({ id: "cc-1", name: "Cloud computer", state: "ready", machine: "default", createdAt: NOW, ...over });

  test("how a Cloud computer can be used from here", () => {
    const paired = buildWorkspace({ devices: [{ id: "cloud-cc-1", name: "Cloud computer", platform: "cloud", capabilities: ["direct-link-host"] }], spaces: [], chats: [], sessions: [], now: NOW });
    const alone = buildWorkspace({ devices: [], spaces: [], chats: [], sessions: [], now: NOW });
    expect(cloudComputerUse(paired, computer({ deviceId: "cloud-cc-1" }))).toBe("ready");
    expect(cloudComputerUse(alone, computer({ deviceId: "cloud-cc-1" }))).toBe("notConnected");
    expect(cloudComputerUse(paired, computer({}))).toBe("notConnected");
    expect(cloudComputerUse(paired, computer({ state: "stopped", deviceId: "cloud-cc-1" }))).toBe("asleep");
    for (const state of ["provisioning", "starting", "updating", "stopping", "deleting"]) {
      expect(cloudComputerUse(paired, computer({ state }))).toBe("busy");
    }
    expect(cloudComputerUse(paired, computer({ state: "error", error: "Out of credits" }))).toBe("error");
  });

  test("a Cloud computer that registered as a plain Linux device is Cloud once the account's list names it", () => {
    // HC11 computers register like any Linux computer; their sessions are on Cloud and a stopped one is asleep, not offline.
    const devices = [{ id: "3f9c2d1e", name: "Cloud computer", platform: "linux", capabilities: [] }];
    const chats = [{ id: "c", deviceId: "3f9c2d1e", archived: false, cwd: "/home/halterio", createdAt: NOW }];
    const before = buildWorkspace({ devices, spaces: [], chats, sessions: [], now: NOW });
    expect(before.deviceById.get("3f9c2d1e")).toMatchObject({ isCloud: false, presence: "offline" });
    const after = buildWorkspace({ devices, spaces: [], chats, sessions: [], cloudDevices: new Set(["3f9c2d1e"]), now: NOW });
    expect(after.deviceById.get("3f9c2d1e")).toMatchObject({ isCloud: true, presence: "asleep" });
    expect(after.byId.get("c")?.onCloud).toBe(true);
  });

  test("release order and the update offer", () => {
    expect(releaseOrder("0.5.0", "0.5.0")).toBe(0);
    expect(releaseOrder("0.4.9", "0.5.0")).toBe(-1);
    expect(releaseOrder("0.10.0", "0.9.0")).toBe(1);
    expect(releaseOrder("v0.5.1-rc.1", "0.5.1")).toBe(-1);
    expect(releaseOrder("0.5.1", "0.5.1-rc.1")).toBe(1);
    expect(releaseOrder("0.5.1+build.7", "0.5.1")).toBe(0);
    expect(releaseOrder("nightly", "0.5.0")).toBe(1);
    expect(cloudComputerCanUpdate(computer({ version: "0.4.2" }), "0.5.0")).toBe(true);
    expect(cloudComputerCanUpdate(computer({ version: "0.5.0" }), "0.5.0")).toBe(false);
    expect(cloudComputerCanUpdate(computer({}), "0.5.0")).toBe(true);
    expect(cloudComputerCanUpdate(computer({ version: "0.4.2" }), undefined)).toBe(false);
    expect(cloudComputerCanUpdate(computer({ version: "0.4.2", state: "stopped" }), "0.5.0")).toBe(false);
  });
});
