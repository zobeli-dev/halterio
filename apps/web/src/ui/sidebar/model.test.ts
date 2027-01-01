import { describe, expect, test } from "bun:test";
import type { ConnectionState } from "../../lib/backend/backend";
import type { Chat, Device, Session, Space } from "../../lib/model/types";
import { buildSidebar, buildWorkspace, sideChatsOf, type WorkspaceSnapshot } from "../../lib/model/view";
import {
  DEFAULT_VIEW,
  HEADER_H,
  connectionNote,
  ROW_GAP,
  ROW_H,
  SECTION_GAP,
  headerKey,
  layoutRows,
  mainSections,
  matchesSession,
  moveCursor,
  parseViewOptions,
  projectInitial,
  rangeBetween,
  searchSections,
  searchTokens,
  sessionRowHeight,
  settledSection,
  sideIntent,
  snoozePresets,
  stableScrollDelta,
  typeAhead,
  visibleRange,
  wakeLabel,
  type LayoutOptions,
} from "./model";

const NOW = 1_800_000_000_000;
const MIN = 60_000;

const device = (id: string, name: string, platform = "macos"): Device => ({ id, name, platform, capabilities: [] });
const space = (id: string, deviceId: string, path: string): Space => ({ id, deviceId, path, createdAt: 1, gitDetected: true }) as Space;
const chat = (id: string, over: Partial<Chat> = {}): Chat => ({ id, deviceId: "mac", archived: false, createdAt: NOW - 60 * MIN, lastMessageAt: NOW - 30 * MIN, lastSeenAt: NOW, title: id, ...over });
const live = (chatId: string, status: Session["status"]): Session => ({ chatId, deviceId: "mac", status, updatedAt: NOW, runningSubagents: 0 });

function workspace(): WorkspaceSnapshot {
  return buildWorkspace({
    now: NOW,
    devices: [device("mac", "Studio"), device("box", "Buildbox", "linux")],
    spaces: [space("sp-k", "mac", "/src/kestrel"), space("sp-t", "box", "/src/tidepool")],
    presence: new Map([["mac", NOW]]),
    chats: [
      chat("relay", { title: "Fix flaky relay test", spaceId: "sp-k", branch: "halterio/quiet-otter", lastMessageAt: NOW - 1 * MIN }),
      chat("side-a", { title: "Why does the port collide?", spaceId: "sp-k", parentChatId: "relay", lastMessageAt: NOW - 2 * MIN }),
      chat("side-b", { title: "Check the changelog", spaceId: "sp-k", parentChatId: "relay", lastMessageAt: NOW - 3 * MIN }),
      chat("rate", { title: "Add rate limiting", spaceId: "sp-k", branch: "halterio/amber-finch", lastMessageAt: NOW - 4 * MIN }),
      chat("audit", { title: "Paginate the audit log", spaceId: "sp-k", lastMessageAt: NOW - 5 * MIN }),
      chat("cold", { title: "Crash on cold start", deviceId: "box", spaceId: "sp-t", branch: "fix/cold-start", lastMessageAt: NOW - 6 * MIN }),
      chat("quick", { title: "Rewrite the quickstart", lastMessageAt: NOW - 7 * MIN }),
      chat("old", { title: "Remove the v1 routes", spaceId: "sp-k", archived: true, lastMessageAt: NOW - 600 * MIN }),
    ],
    sessions: [live("relay", "working"), live("rate", "awaitingInput")],
    pullRequests: [
      { chatId: "audit", url: "https://github.com/x/kestrel/pull/212", source: "created", linkedAt: NOW, summary: { provider: "github", number: 212, title: "Paginate", url: "https://github.com/x/kestrel/pull/212", state: "open", baseRef: "main", headRef: "b" } },
    ],
    preferences: { pinsReady: true },
    pinnedIds: ["quick"],
  });
}

const options = (ws: WorkspaceSnapshot, over: Partial<LayoutOptions> = {}): LayoutOptions => ({
  compact: false,
  showBranch: true,
  collapsed: {},
  expanded: new Set(),
  sideChats: (id) => sideChatsOf(ws, id),
  ...over,
});

describe("view options", () => {
  test("keep valid fields and default the rest", () => {
    expect(parseViewOptions(null)).toEqual(DEFAULT_VIEW);
    expect(parseViewOptions({ organize: "device", sort: "nope", compact: true })).toEqual({ organize: "device", sort: "updated", compact: true, showBranch: true });
  });
});

describe("search", () => {
  const ws = workspace();
  const byId = (id: string) => ws.byId.get(id)!;

  test("matches every word in the title, project, branch or pull-request number", () => {
    expect(searchTokens("  Relay  FIX ")).toEqual(["relay", "fix"]);
    expect(matchesSession(byId("relay"), searchTokens("relay fix"))).toBe(true);
    expect(matchesSession(byId("relay"), searchTokens("relay nope"))).toBe(false);
    expect(matchesSession(byId("rate"), searchTokens("amber"))).toBe(true);
    expect(matchesSession(byId("cold"), searchTokens("tidepool"))).toBe(true);
    expect(matchesSession(byId("audit"), searchTokens("#212"))).toBe(true);
    expect(matchesSession(byId("quick"), [])).toBe(true);
  });

  test("results keep their sections, include the shelves, and find a session through a side chat", () => {
    const model = buildSidebar(ws, { organize: "attention" });
    const hits = searchSections(model, ws, searchTokens("port"));
    expect(hits.map((s) => [s.key, s.sessions.map((x) => x.id)])).toEqual([["group:running", ["relay"]]]);
    const settled = searchSections(model, ws, searchTokens("v1"));
    expect(settled.map((s) => s.key)).toEqual(["settled"]);
    expect(searchSections(model, ws, searchTokens("zzz"))).toEqual([]);
  });

  test("a search lists only the matching side chats and ignores collapsed sections", () => {
    const model = buildSidebar(ws, { organize: "attention" });
    const tokens = searchTokens("port");
    const layout = layoutRows(searchSections(model, ws, tokens), options(ws, { searching: tokens, collapsed: { "group:running": true } }));
    expect(layout.rows.map((r) => r.key)).toEqual(["h:group:running", "relay", "side-a"]);
    expect(layout.matches).toEqual(["side-a"]);
    expect(sideIntent(layout, "relay", "ArrowLeft")).toEqual({ type: "move", key: "h:group:running" });
    expect(sideIntent(layout, "h:group:running", "ArrowLeft")).toBeUndefined();
  });

  test("matches include every hit in order, even when both parent and child match", () => {
    const model = buildSidebar(ws, { organize: "attention" });
    const tokens = searchTokens("kestrel");
    const layout = layoutRows(searchSections(model, ws, tokens), options(ws, { searching: tokens }));
    expect(layout.matches?.slice(layout.matches.indexOf("relay"), layout.matches.indexOf("relay") + 3)).toEqual(["relay", "side-a", "side-b"]);
    expect(layout.matches).toContain("old");
    expect(layout.matches).not.toContain("cold");
  });
});

describe("layout", () => {
  const ws = workspace();
  const model = buildSidebar(ws, { organize: "attention" });
  const sections = mainSections(model, ws);

  test("sections come in order: pinned, then the attention groups", () => {
    expect(sections.map((s) => s.key)).toEqual(["pinned", "group:needs-you", "group:running", "group:recent"]);
  });

  test("row heights follow the desktop", () => {
    const o = { compact: false, showBranch: true };
    expect(sessionRowHeight({ branch: undefined, pullRequest: undefined }, o)).toBe(45);
    expect(sessionRowHeight({ branch: "main", pullRequest: undefined }, o)).toBe(61);
    expect(sessionRowHeight(ws.byId.get("audit")!, o)).toBe(63);
    expect(sessionRowHeight({ branch: "main", pullRequest: undefined }, { compact: false, showBranch: false })).toBe(45);
    expect(sessionRowHeight(ws.byId.get("audit")!, { compact: true, showBranch: true })).toBe(29);
  });

  test("rows stack with 2px gaps and 12px between sections", () => {
    const layout = layoutRows(sections, options(ws));
    expect(layout.rows.map((r) => r.key)).toEqual(["h:pinned", "quick", "h:group:needs-you", "rate", "h:group:running", "relay", "h:group:recent", "audit", "cold"]);
    const [h0, quick, h1, rate] = layout.rows;
    expect(h0).toMatchObject({ top: 0, height: HEADER_H });
    expect(quick).toMatchObject({ top: HEADER_H + ROW_GAP, height: ROW_H.plain });
    expect(h1!.top).toBe(quick!.top + quick!.height + SECTION_GAP);
    expect(rate).toMatchObject({ top: h1!.top + HEADER_H + ROW_GAP, height: ROW_H.branch });
    const last = layout.rows[layout.rows.length - 1]!;
    expect(layout.height).toBe(last.top + last.height);
    // No row overlaps the one before it.
    layout.rows.forEach((row, i) => i > 0 && expect(row.top).toBeGreaterThanOrEqual(layout.rows[i - 1]!.top + layout.rows[i - 1]!.height));
  });

  test("a collapsed section keeps its header and count; a custom section follows its synced state until changed", () => {
    const layout = layoutRows(sections, options(ws, { collapsed: { "group:recent": true } }));
    expect(layout.rows.at(-1)).toMatchObject({ kind: "header", key: "h:group:recent", collapsed: true, count: 2 });
    const custom = [{ key: "section:a", label: "Later", sessions: [ws.byId.get("audit")!], collapsedByDefault: true }];
    expect(layoutRows(custom, options(ws)).rows).toHaveLength(1);
    expect(layoutRows(custom, options(ws, { collapsed: { "section:a": false } })).rows).toHaveLength(2);
  });

  test("side chats list under an expanded session as one-line rows", () => {
    const closed = layoutRows(sections, options(ws));
    expect(closed.rows.find((r) => r.key === "relay")).toMatchObject({ expanded: false });
    expect(closed.rows.find((r) => r.key === "rate")).toMatchObject({ expanded: undefined });
    const open = layoutRows(sections, options(ws, { expanded: new Set(["relay"]) }));
    const at = open.indexByKey.get("relay")!;
    expect(open.rows.slice(at, at + 3).map((r) => [r.key, r.level, r.height])).toEqual([
      ["relay", 2, 61],
      ["side-a", 3, 29],
      ["side-b", 3, 29],
    ]);
    expect(open.rows[at + 1]).toMatchObject({ parentKey: "relay", compact: true, index: 0, setSize: 2 });
  });

  test("compact density and the shelves use one-line rows", () => {
    const compact = layoutRows(sections, options(ws, { compact: true }));
    expect(compact.rows.filter((r) => r.kind === "session").every((r) => r.height === 29)).toBe(true);
    const shelf = layoutRows([settledSection(model)], options(ws, { headers: false }));
    expect(shelf.rows.map((r) => [r.key, r.top, r.height])).toEqual([["old", 0, 29]]);
  });

  test("touch targets fit inside headers, compact rows, side chats and shelves", () => {
    const touch = options(ws, { compact: true, touch: true, expanded: new Set(["relay"]) });
    const rows = layoutRows(sections, touch).rows;
    expect(rows.some((row) => row.level === 3)).toBe(true);
    expect(rows.every((row) => row.height === 44)).toBe(true);
    for (let i = 1; i < rows.length; i++) expect(rows[i]!.top - rows[i - 1]!.top).toBeGreaterThanOrEqual(44);
    expect(layoutRows([settledSection(model)], { ...touch, headers: false }).height).toBe(44);
    const full = layoutRows(sections, { ...touch, compact: false });
    expect(full.rows.find((row) => row.key === "relay")).toMatchObject({ height: 85, actionLine: true });
  });

  test("by device, a header carries the computer's presence", () => {
    const byDevice = mainSections(buildSidebar(ws, { organize: "device" }), ws);
    expect(byDevice.map((s) => [s.label, s.presence])).toEqual([
      ["Pinned", undefined],
      ["Studio", "online"],
      ["Buildbox", "offline"],
    ]);
  });
});

describe("windowing", () => {
  const rows = Array.from({ length: 300 }, (_, i) => ({ top: i * 47, height: 45 }));

  test("draws only the rows in view, plus the overscan", () => {
    expect(visibleRange(rows, 0, 470)).toEqual([0, 10]);
    expect(visibleRange(rows, 46, 470)).toEqual([1, 11]);
    expect(visibleRange(rows, 44, 470)).toEqual([0, 11]);
    expect(visibleRange(rows, 4700, 470, 94)).toEqual([98, 112]);
    expect(visibleRange(rows, 300 * 47, 470)).toEqual([300, 300]);
    expect(visibleRange([], 0, 470)).toEqual([0, 0]);
  });

  test("the window stays small however long the list is", () => {
    const [start, end] = visibleRange(rows, 9000, 800, 200);
    expect(end - start).toBeLessThan(30);
  });

  test("scroll anchoring follows the rows that moved together, not the one that jumped", () => {
    const visible = [
      { key: "a", top: 1000 },
      { key: "b", top: 1047 },
      { key: "c", top: 1094 },
    ];
    // A row was added above: everything shifts by 47.
    expect(stableScrollDelta(visible, (k) => ({ a: 1047, b: 1094, c: 1141 })[k])).toBe(47);
    // `a` jumped to the top of the list; `b` and `c` closed the gap.
    expect(stableScrollDelta(visible, (k) => ({ a: 30, b: 1000, c: 1047 })[k])).toBe(-47);
    // Nothing moved, or nothing is left to follow.
    expect(stableScrollDelta(visible, (k) => ({ a: 1000, b: 1047, c: 1094 })[k])).toBe(0);
    expect(stableScrollDelta(visible, () => undefined)).toBe(0);
    // A tie keeps the smaller move.
    expect(stableScrollDelta(visible.slice(0, 2), (k) => ({ a: 1000, b: 2000 })[k])).toBe(0);
  });
});

describe("keyboard", () => {
  const ws = workspace();
  const sections = mainSections(buildSidebar(ws, { organize: "attention" }), ws);
  const layout = layoutRows(sections, options(ws, { expanded: new Set(["relay"]) }));
  // h:pinned, quick, h:needs-you, rate, h:running, relay, side-a, side-b, h:recent, audit, cold

  test("arrows, Home, End and paging move the cursor and stop at the ends", () => {
    expect(moveCursor(layout, undefined, "ArrowDown")).toBe("h:pinned");
    expect(moveCursor(layout, undefined, "ArrowUp")).toBe("cold");
    expect(moveCursor(layout, "quick", "ArrowDown")).toBe("h:group:needs-you");
    expect(moveCursor(layout, "relay", "ArrowDown")).toBe("side-a");
    expect(moveCursor(layout, "h:pinned", "ArrowUp")).toBe("h:pinned");
    expect(moveCursor(layout, "cold", "ArrowDown")).toBe("cold");
    expect(moveCursor(layout, "rate", "Home")).toBe("h:pinned");
    expect(moveCursor(layout, "rate", "End")).toBe("cold");
    expect(moveCursor(layout, "quick", "PageDown", 4)).toBe("relay");
    expect(moveCursor(layout, "quick", "PageUp", 4)).toBe("h:pinned");
    expect(moveCursor(layout, "gone", "ArrowDown")).toBe("h:pinned");
    expect(moveCursor(layoutRows([], options(ws)), undefined, "ArrowDown")).toBeUndefined();
  });

  test("Right opens or steps in; Left closes or steps out", () => {
    const closed = layoutRows(sections, options(ws, { collapsed: { pinned: true } }));
    expect(sideIntent(closed, "h:pinned", "ArrowRight")).toEqual({ type: "toggleSection", sectionKey: "pinned" });
    expect(sideIntent(closed, "h:pinned", "ArrowLeft")).toBeUndefined();
    expect(sideIntent(layout, "h:pinned", "ArrowRight")).toEqual({ type: "move", key: "quick" });
    expect(sideIntent(layout, "h:pinned", "ArrowLeft")).toEqual({ type: "toggleSection", sectionKey: "pinned" });
    expect(sideIntent(closed, "relay", "ArrowRight")).toEqual({ type: "toggleSideChats", chatId: "relay" });
    expect(sideIntent(layout, "relay", "ArrowRight")).toEqual({ type: "move", key: "side-a" });
    expect(sideIntent(layout, "relay", "ArrowLeft")).toEqual({ type: "toggleSideChats", chatId: "relay" });
    expect(sideIntent(layout, "side-b", "ArrowLeft")).toEqual({ type: "move", key: "relay" });
    expect(sideIntent(layout, "rate", "ArrowLeft")).toEqual({ type: "move", key: headerKey("group:needs-you") });
    expect(sideIntent(layout, "rate", "ArrowRight")).toBeUndefined();
    expect(sideIntent(layout, undefined, "ArrowRight")).toBeUndefined();
  });

  test("type-ahead finds the next title, cycles on a repeated letter, and wraps", () => {
    expect(typeAhead(layout, undefined, "p")).toBe("audit");
    expect(typeAhead(layout, "quick", "c")).toBe("side-b");
    expect(typeAhead(layout, "side-b", "c")).toBe("cold");
    expect(typeAhead(layout, "cold", "c")).toBe("side-b");
    expect(typeAhead(layout, "cold", "cr")).toBe("cold");
    expect(typeAhead(layout, "cold", "ch")).toBe("side-b");
    expect(typeAhead(layout, "quick", "zz")).toBeUndefined();
    expect(typeAhead(layout, "quick", "")).toBeUndefined();
  });

  test("a shift range takes the sessions between two rows, headers skipped", () => {
    expect(rangeBetween(layout, "quick", "relay")).toEqual(["quick", "rate", "relay"]);
    expect(rangeBetween(layout, "cold", "relay")).toEqual(["relay", "side-a", "side-b", "audit", "cold"]);
    expect(rangeBetween(layout, "rate", "rate")).toEqual(["rate"]);
    expect(rangeBetween(layout, "gone", "rate")).toEqual([]);
  });
});

describe("snooze", () => {
  const at = (y: number, m: number, d: number, h: number, min = 0) => new Date(y, m - 1, d, h, min);
  const labels = (now: Date) => snoozePresets(now).map((p) => p.label);

  test("the desktop's presets", () => {
    // Thursday morning.
    const thursday = at(2026, 10, 29, 10, 30);
    expect(labels(thursday)).toEqual(["In 1 hour", "This evening", "Tomorrow", "Next week"]);
    const presets = snoozePresets(thursday);
    expect(presets[0]!.until).toBe(thursday.getTime() + 3_600_000);
    expect(new Date(presets[1]!.until)).toEqual(at(2026, 10, 29, 18));
    expect(new Date(presets[2]!.until)).toEqual(at(2026, 10, 30, 9));
    expect(new Date(presets[3]!.until)).toEqual(at(2026, 11, 2, 9));
    // After 17:00 there is no "This evening", and on a Sunday "Tomorrow" is next week.
    expect(labels(at(2026, 11, 1, 19))).toEqual(["In 1 hour", "Tomorrow"]);
    // A Monday: next week is seven days out.
    expect(new Date(snoozePresets(at(2026, 11, 2, 8))[3]!.until)).toEqual(at(2026, 11, 9, 9));
  });

  test("wake labels name the day only when it differs", () => {
    const now = at(2026, 10, 29, 10);
    expect(wakeLabel(at(2026, 10, 29, 18).getTime(), now)).toBe("18:00");
    expect(wakeLabel(at(2026, 10, 30, 9).getTime(), now)).toBe("Tomorrow 9:00");
    expect(wakeLabel(at(2026, 11, 2, 9).getTime(), now)).toBe("Mon 9:00");
    expect(wakeLabel(at(2026, 11, 12, 9).getTime(), now)).toBe("Nov 12");
    expect(wakeLabel(at(2026, 10, 29, 9, 5).getTime(), now)).toBe("9:05");
  });
});

describe("helpers", () => {
  test("project initial", () => {
    expect(projectInitial("kestrel")).toBe("K");
    expect(projectInitial(".dotfiles")).toBe("D");
    expect(projectInitial("---")).toBeUndefined();
  });
});

describe("connection note", () => {
  const ws = workspace();
  const base: ConnectionState = { browserOnline: true, registry: "connected", home: { deviceId: "mac", status: "connected", choices: ["mac"], pinned: false }, links: new Map() };

  test("nothing to say when all is well, or before the first state", () => {
    expect(connectionNote(base, ws)).toBeUndefined();
    expect(connectionNote({ ...base, home: { ...base.home, deviceId: null, status: "none", choices: [] } }, { ...ws, loaded: false })).toBeUndefined();
  });

  test("no computer online says what still works", () => {
    const note = connectionNote({ ...base, home: { deviceId: null, status: "none", choices: [], pinned: false } }, ws);
    expect(note?.title).toBe("No computer is online");
    expect(note?.body).toContain("settle or reopen");
    expect(note?.action).toBe("computers");
  });

  test("offline and reconnecting win over the computers' state", () => {
    const none = { deviceId: null, status: "none" as const, choices: [], pinned: false };
    expect(connectionNote({ ...base, browserOnline: false, home: none }, ws)?.title).toBe("Your device is offline");
    expect(connectionNote({ ...base, registry: "offline" }, ws)?.title).toBe("Your device is offline");
    expect(connectionNote({ ...base, registry: "reconnecting", home: none }, ws)?.title).toBe("Reconnecting…");
  });

  test("an unreachable home computer is named", () => {
    expect(connectionNote({ ...base, home: { ...base.home, status: "unreachable" } }, ws)?.title).toBe("Couldn’t reach Studio");
    expect(connectionNote({ ...base, home: { ...base.home, deviceId: "gone", status: "unreachable" } }, ws)?.title).toBe("Couldn’t reach your computer");
  });
});
