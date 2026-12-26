import { describe, expect, test } from "bun:test";
import {
  activeTab,
  closeTab,
  defaultTabTitle,
  EMPTY_PANE,
  MAX_PANES,
  MAX_TABS,
  openTab,
  parsePane,
  parsePanes,
  prunePanes,
  selectTab,
  setMaximized,
  setTabParams,
  showLauncher,
  type OpenRequest,
  type PaneTabs,
} from "./tabs";
import type { SurfaceParams } from "./types";

const one = (surface: string, params: SurfaceParams = {}): OpenRequest => ({ surface, params, multiple: false });
const many = (surface: string, params: SurfaceParams = {}, extra: Partial<OpenRequest> = {}): OpenRequest => ({ surface, params, multiple: true, ...extra });
const byPath = (tab: { params: SurfaceParams }) => (typeof tab.params.path === "string" ? tab.params.path : undefined);
const keys = (pane: PaneTabs) => pane.tabs.map((t) => t.key);
const acceptAll = (_surface: string, params: SurfaceParams) => params;

describe("opening", () => {
  test("a first surface becomes the only tab and shows", () => {
    const pane = openTab(EMPTY_PANE, one("changes"), 1);
    expect(keys(pane)).toEqual(["changes"]);
    expect(pane.active).toBe("changes");
    expect(pane.visits).toEqual(["changes"]);
    expect(pane.touched).toBe(1);
  });

  test("opening a single-instance surface again focuses its tab", () => {
    let pane = openTab(EMPTY_PANE, one("changes"), 1);
    pane = openTab(pane, one("pullRequest"), 2);
    pane = openTab(pane, one("changes"), 3);
    expect(keys(pane)).toEqual(["changes", "pullRequest"]);
    expect(pane.active).toBe("changes");
    expect(pane.visits).toEqual(["pullRequest", "changes"]);
  });

  test("new params replace a focused single-instance tab's; none keep them", () => {
    let pane = openTab(EMPTY_PANE, one("pullRequest", { url: "a" }), 1);
    pane = openTab(pane, one("pullRequest"), 2);
    expect(pane.tabs[0]?.params).toEqual({ url: "a" });
    pane = openTab(pane, one("pullRequest", { url: "b" }), 3);
    expect(pane.tabs[0]?.params).toEqual({ url: "b" });
  });

  test("a multiple surface without an instance key: newInstance adds tabs keyed -2, -3", () => {
    let pane = openTab(EMPTY_PANE, many("terminal"), 1);
    pane = openTab(pane, many("terminal", {}, { newInstance: true }), 2);
    pane = openTab(pane, many("terminal", {}, { newInstance: true }), 3);
    expect(keys(pane)).toEqual(["terminal", "terminal-2", "terminal-3"]);
    expect(pane.active).toBe("terminal-3");
  });

  test("a plain open of a multiple surface focuses its most recently visited tab", () => {
    let pane = openTab(EMPTY_PANE, many("terminal"), 1);
    pane = openTab(pane, many("terminal", {}, { newInstance: true }), 2);
    pane = openTab(pane, one("changes"), 3);
    pane = selectTab(pane, "terminal", 4);
    pane = selectTab(pane, "changes", 5);
    pane = openTab(pane, many("terminal"), 6);
    expect(keys(pane)).toEqual(["terminal", "terminal-2", "changes"]);
    expect(pane.active).toBe("terminal");
    // None open yet: a new tab.
    pane = openTab(pane, many("files"), 7);
    expect(pane.active).toBe("files");
  });

  test("default titles number the later instances of a multiple surface", () => {
    expect(defaultTabTitle("Terminal", { key: "terminal", surface: "terminal" })).toBe("Terminal");
    expect(defaultTabTitle("Terminal", { key: "terminal-2", surface: "terminal" })).toBe("Terminal 2");
    expect(defaultTabTitle("Terminal", { key: "terminal-12", surface: "terminal" })).toBe("Terminal 12");
    expect(defaultTabTitle("Changes", { key: "changes", surface: "changes" })).toBe("Changes");
    expect(defaultTabTitle("Odd", { key: "odd-x", surface: "odd" })).toBe("Odd");
  });

  test("a multiple surface with the same instance key focuses; newInstance forces a new tab", () => {
    let pane = openTab(EMPTY_PANE, many("files", { path: "a.ts" }, { instance: "a.ts" }), 1, byPath);
    pane = openTab(pane, many("files", { path: "b.ts" }, { instance: "b.ts" }), 2, byPath);
    pane = openTab(pane, many("files", { path: "a.ts" }, { instance: "a.ts" }), 3, byPath);
    expect(keys(pane)).toEqual(["files", "files-2"]);
    expect(pane.active).toBe("files");
    pane = openTab(pane, many("files", { path: "a.ts" }, { instance: "a.ts", newInstance: true }), 4, byPath);
    expect(keys(pane)).toEqual(["files", "files-3", "files-2"]);
  });

  test("a new tab goes right after the showing one", () => {
    let pane = openTab(EMPTY_PANE, one("changes"), 1);
    pane = openTab(pane, one("pullRequest"), 2);
    pane = selectTab(pane, "changes", 3);
    pane = openTab(pane, many("terminal"), 4);
    expect(keys(pane)).toEqual(["changes", "terminal", "pullRequest"]);
  });

  test("from the launcher a new tab goes last", () => {
    let pane = openTab(EMPTY_PANE, one("changes"), 1);
    pane = openTab(pane, one("pullRequest"), 2);
    pane = selectTab(pane, "changes", 3);
    pane = showLauncher(pane, 4);
    pane = openTab(pane, many("terminal"), 5);
    expect(keys(pane)).toEqual(["changes", "pullRequest", "terminal"]);
  });

  test("past MAX_TABS the least recently visited tab that is not showing goes", () => {
    let pane = EMPTY_PANE;
    for (let i = 0; i < MAX_TABS; i++) pane = openTab(pane, many("terminal", {}, { newInstance: true }), i);
    pane = selectTab(pane, "terminal", 100);
    pane = openTab(pane, one("changes"), 101);
    expect(pane.tabs.length).toBe(MAX_TABS);
    expect(keys(pane)).not.toContain("terminal-2");
    expect(keys(pane)).toContain("terminal");
    expect(pane.active).toBe("changes");
  });

  test("the tab opened in place of a dropped one gets a key no tab had (not the dropped tab's)", () => {
    let pane = EMPTY_PANE;
    for (let i = 0; i < MAX_TABS; i++) pane = openTab(pane, many("terminal", {}, { newInstance: true }), i);
    // "terminal" is the least recently visited: it goes, and the new tab must not reuse its key.
    pane = openTab(pane, many("terminal", {}, { newInstance: true }), 100);
    expect(keys(pane)).not.toContain("terminal");
    expect(pane.active).toBe(`terminal-${MAX_TABS + 1}`);
    expect(pane.tabs.length).toBe(MAX_TABS);
  });

  test("a tab that holds something is never dropped; a pane full of them opens nothing", () => {
    const holdsShell = (t: { surface: string }) => t.surface === "terminal";
    let pane = openTab(EMPTY_PANE, one("changes"), 0, undefined, holdsShell);
    for (let i = 1; i < MAX_TABS; i++) pane = openTab(pane, many("terminal", {}, { newInstance: true }), i, undefined, holdsShell);
    // "changes" is the oldest visit and holds nothing: it is the one that goes.
    pane = openTab(pane, many("terminal", {}, { newInstance: true }), 50, undefined, holdsShell);
    expect(keys(pane)).not.toContain("changes");
    expect(pane.tabs.filter((t) => t.surface === "terminal").length).toBe(MAX_TABS);
    // Now every tab holds a shell: nothing opens, and the pane is returned as it was.
    const full = pane;
    expect(openTab(full, many("terminal", {}, { newInstance: true }), 51, undefined, holdsShell)).toBe(full);
    expect(openTab(full, one("changes"), 52, undefined, holdsShell)).toBe(full);
    // Focusing a tab that is open still works.
    expect(openTab(full, many("terminal"), 53, undefined, holdsShell).active).toBe(full.visits.at(-1) ?? null);
  });

  test("past MAX_TABS a kept tab is skipped; when every other tab is kept the pane is unchanged", () => {
    let pane = EMPTY_PANE;
    for (let i = 0; i < MAX_TABS; i++) pane = openTab(pane, many("terminal", {}, { newInstance: true }), i);
    const keepTwo = (tab: { key: string }) => tab.key === "terminal-2";
    pane = selectTab(pane, "terminal", 100);
    pane = openTab(pane, one("changes"), 101, undefined, keepTwo);
    expect(pane.tabs.length).toBe(MAX_TABS);
    expect(keys(pane)).toContain("terminal-2");
    expect(keys(pane)).not.toContain("terminal-3");

    const keepAll = () => true;
    expect(openTab(pane, one("pullRequest"), 102, undefined, keepAll)).toBe(pane);
    // Focusing an open tab is not opening one.
    expect(openTab(pane, one("changes"), 103, undefined, keepAll).active).toBe("changes");
  });
});

describe("selecting, closing, the launcher", () => {
  const three = () => {
    let pane = openTab(EMPTY_PANE, one("changes"), 1);
    pane = openTab(pane, one("pullRequest"), 2);
    pane = openTab(pane, many("terminal"), 3);
    return selectTab(pane, "changes", 4);
  };

  test("select records the visit and ignores unknown or current keys", () => {
    const pane = three();
    expect(pane.visits).toEqual(["pullRequest", "terminal", "changes"]);
    expect(selectTab(pane, "nope", 5)).toBe(pane);
    expect(selectTab(pane, "changes", 5)).toBe(pane);
  });

  test("closing the showing tab shows the one visited most recently", () => {
    const pane = closeTab(three(), "changes", 5);
    expect(pane.active).toBe("terminal");
    expect(keys(pane)).toEqual(["pullRequest", "terminal"]);
  });

  test("closing another tab keeps the showing one", () => {
    const pane = closeTab(three(), "pullRequest", 5);
    expect(pane.active).toBe("changes");
    expect(pane.visits).toEqual(["terminal", "changes"]);
  });

  test("closing the last tab shows the launcher", () => {
    const pane = closeTab(openTab(EMPTY_PANE, one("changes"), 1), "changes", 2);
    expect(pane.tabs).toEqual([]);
    expect(pane.active).toBeNull();
    expect(activeTab(pane)).toBeUndefined();
  });

  test("the launcher keeps the tabs; closing while it shows keeps it showing", () => {
    let pane = showLauncher(three(), 5);
    expect(pane.active).toBeNull();
    expect(pane.tabs.length).toBe(3);
    pane = closeTab(pane, "terminal", 6);
    expect(pane.active).toBeNull();
  });

  test("params merge, and undefined removes a key", () => {
    let pane = openTab(EMPTY_PANE, many("terminal", { id: "t1" }), 1);
    pane = setTabParams(pane, "terminal", { title: "zsh" }, 2);
    expect(pane.tabs[0]?.params).toEqual({ id: "t1", title: "zsh" });
    pane = setTabParams(pane, "terminal", { title: undefined }, 3);
    expect(pane.tabs[0]?.params).toEqual({ id: "t1" });
    expect(setTabParams(pane, "terminal", { id: "t1" }, 4)).toBe(pane);
  });

  test("maximized is per pane and a no-op when unchanged", () => {
    const pane = setMaximized(EMPTY_PANE, true, 1);
    expect(pane.maximized).toBe(true);
    expect(setMaximized(pane, true, 2)).toBe(pane);
  });
});

describe("storage", () => {
  test("a stored pane round-trips", () => {
    let pane = openTab(EMPTY_PANE, one("changes"), 1);
    pane = openTab(pane, many("terminal", { id: "t1" }), 2);
    pane = setMaximized(pane, true, 3);
    expect(parsePane(JSON.parse(JSON.stringify(pane)), acceptAll)).toEqual(pane);
  });

  test("malformed tabs are dropped, not trusted", () => {
    const pane = parsePane(
      {
        tabs: [
          { key: "changes", surface: "changes" },
          { key: "changes", surface: "changes" },
          { key: "bad key<script>", surface: "x" },
          { key: "obj", surface: "terminal", params: { nested: { a: 1 } } },
          { key: "nan", surface: "terminal", params: { n: Number.NaN } },
          "junk",
          null,
          { key: "gone", surface: "removed" },
          { key: "terminal", surface: "terminal", params: { id: "t1", n: 2, ok: true, none: null } },
        ],
        active: "gone",
        visits: ["gone", "terminal", 7, "terminal"],
        maximized: "yes",
        touched: "now",
      },
      (surface, params) => (surface === "removed" ? undefined : params),
    );
    expect(pane?.tabs).toEqual([
      { key: "changes", surface: "changes", params: {} },
      { key: "terminal", surface: "terminal", params: { id: "t1", n: 2, ok: true, none: null } },
    ]);
    expect(pane?.active).toBe("terminal");
    expect(pane?.visits).toEqual(["terminal"]);
    expect(pane?.maximized).toBe(false);
    expect(pane?.touched).toBe(0);
  });

  test("a stored launcher stays the launcher", () => {
    const pane = parsePane({ tabs: [{ key: "changes", surface: "changes" }], active: null, visits: ["changes"] }, acceptAll);
    expect(pane?.active).toBeNull();
  });

  test("anything that is not a pane map reads as empty", () => {
    for (const raw of [null, 3, "x", [], { "s:a": "no" }]) expect(parsePanes(raw, acceptAll)).toEqual({});
    expect(Object.keys(parsePanes({ "x:a": { tabs: [{ key: "changes", surface: "changes" }] } }, acceptAll))).toEqual([]);
  });

  test("only the most recent panes are kept, and empty ones are dropped", () => {
    const panes: Record<string, PaneTabs> = {};
    for (let i = 0; i < MAX_PANES + 5; i++) panes[`s:${i}`] = openTab(EMPTY_PANE, one("changes"), i);
    panes["s:empty"] = { ...EMPTY_PANE, touched: 10_000 };
    panes["s:max"] = { ...EMPTY_PANE, maximized: true, touched: 10_001 };
    const kept = prunePanes(panes);
    expect(Object.keys(kept).length).toBe(MAX_PANES);
    expect(kept["s:empty"]).toBeUndefined();
    expect(kept["s:max"]).toBeDefined();
    expect(kept["s:0"]).toBeUndefined();
    expect(kept[`s:${MAX_PANES + 4}`]).toBeDefined();
  });

  test("panes with a tab that holds something are the last to be forgotten", () => {
    const holdsShell = (t: { surface: string }) => t.surface === "terminal";
    const panes: Record<string, PaneTabs> = { "s:old-shell": openTab(EMPTY_PANE, many("terminal"), 0) };
    for (let i = 1; i <= MAX_PANES + 5; i++) panes[`s:${i}`] = openTab(EMPTY_PANE, one("changes"), i);
    const kept = prunePanes(panes, holdsShell);
    expect(Object.keys(kept).length).toBe(MAX_PANES);
    expect(kept["s:old-shell"]).toBeDefined();
    expect(kept["s:1"]).toBeUndefined();
    expect(kept[`s:${MAX_PANES + 5}`]).toBeDefined();
    // The same rule when stored panes are read.
    expect(parsePanes(JSON.parse(JSON.stringify(panes)), acceptAll, holdsShell)["s:old-shell"]).toBeDefined();
    expect(parsePanes(JSON.parse(JSON.stringify(panes)), acceptAll)["s:old-shell"]).toBeUndefined();
  });
});
