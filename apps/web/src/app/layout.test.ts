import { describe, expect, test } from "bun:test";
import { CHAT_MIN, COMPACT_MAX, DOCK_MIN, OVERLAY_GAP, RIGHT_PANE, SIDEBAR, TITLEBAR_CLUSTER, fitPane, paneAcrossTiers, parseLayout, shellLayout, tierFor, widenForSurface, widenedPaneWidth, type LayoutState } from "./layout";

describe("widenedPaneWidth (a surface's wantsWidth)", () => {
  test("raises a narrower saved width to what the surface wants", () => {
    expect(widenedPaneWidth(520, 640, 1000)).toBe(640);
  });

  test("never narrows: a wider saved width stays, so the resizer's choice holds", () => {
    expect(widenedPaneWidth(700, 640, 1000)).toBe(700);
    // After the person narrows the pane below `wants`, it is `widenForSurface` that leaves
    // it to them (it widens once per surface); this function on its own would widen.
    expect(widenedPaneWidth(400, 640, 1000)).toBe(640);
  });

  test("stays within the room the conversation leaves, and the pane's limits", () => {
    expect(widenedPaneWidth(520, 640, 580)).toBe(580);
    // No room at all: the saved width stays (`fitPane` makes the rendered pane yield).
    expect(widenedPaneWidth(380, 640, 200)).toBe(380);
    expect(widenedPaneWidth(520, 5000, 5000)).toBe(RIGHT_PANE.max);
  });
});

describe("widenForSurface (wantsWidth applies once per surface, in this browser)", () => {
  const base: LayoutState = { sidebarOpen: true, sidebarWidth: 256, rightPaneOpen: true, rightPaneWidth: 520, widened: [] };

  test("the first show widens and remembers the surface", () => {
    expect(widenForSurface(base, "terminal", 800, 1000)).toEqual({ widened: ["terminal"], rightPaneWidth: 800 });
  });

  test("after that, a narrower width sticks: another tab, another session, a reload", () => {
    const after = { ...base, rightPaneWidth: 480, widened: ["terminal"] };
    expect(widenForSurface(after, "terminal", 800, 1000)).toBeNull();
    // A reload reads the stored layout back, with the surface still remembered.
    const reloaded = parseLayout(JSON.parse(JSON.stringify(after)));
    expect(reloaded.rightPaneWidth).toBe(480);
    expect(widenForSurface(reloaded, "terminal", 800, 1000)).toBeNull();
  });

  test("a surface that wants less than the saved width is remembered without a width change", () => {
    expect(widenForSurface({ ...base, rightPaneWidth: 900 }, "screen", 800, 1000)).toEqual({ widened: ["screen"] });
  });

  test("other surfaces still get their first widening", () => {
    expect(widenForSurface({ ...base, widened: ["terminal"] }, "cloudDesktop", 700, 1000)).toEqual({ widened: ["terminal", "cloudDesktop"], rightPaneWidth: 700 });
  });
});

describe("fitPane (the pane yields to the conversation)", () => {
  const room = (viewport: number, sidebar: number = SIDEBAR.default) => viewport - sidebar - CHAT_MIN;

  test("a window with room renders the saved width", () => {
    expect(fitPane(520, room(1440))).toEqual({ width: 520, min: RIGHT_PANE.min, max: 1440 - 256 - CHAT_MIN });
    expect(fitPane(520, room(2400)).max).toBe(RIGHT_PANE.max);
    expect(fitPane(520, room(1280)).width).toBe(520);
  });

  test("a window short of room renders the pane narrower, and the resizer's range is what fits", () => {
    // iPad Air landscape: 1180, sidebar 256, saved 520.
    const fit = fitPane(520, room(1180));
    expect(fit.width).toBe(484);
    expect(SIDEBAR.default + CHAT_MIN + fit.width).toBe(1180);
    expect(fit.max).toBe(484);
    expect(fit.min).toBeLessThanOrEqual(fit.width);
  });

  test("never narrower than the floor", () => {
    expect(fitPane(520, 100).width).toBe(RIGHT_PANE.floor);
  });

  test("the saved width stays within the pane's limits", () => {
    expect(fitPane(5000, 5000).width).toBe(RIGHT_PANE.max);
    expect(fitPane(100, 1000).width).toBe(RIGHT_PANE.min);
  });
});

describe("tierFor (real device widths)", () => {
  test("phones and the iPad mini are phones", () => {
    for (const w of [360, 390, 430, 744, COMPACT_MAX]) expect(tierFor(w)).toBe("phone");
  });
  test("tablets in portrait and phones in landscape are tablets", () => {
    for (const w of [768, 800, 810, 820, 834, 844, 932, DOCK_MIN - 1]) expect(tierFor(w)).toBe("tablet");
  });
  test("tablets in landscape and computers are desktops", () => {
    for (const w of [DOCK_MIN, 1080, 1133, 1180, 1194, 1280, 1366, 1440]) expect(tierFor(w)).toBe("desktop");
  });
});

describe("shellLayout (the three tiers)", () => {
  const saved = { sidebarOpen: true, sidebarWidth: 256, rightPaneWidth: 520 };

  test("phone: drawer sidebar, the pane covers the conversation", () => {
    const l = shellLayout(390, saved);
    expect(l).toMatchObject({ tier: "phone", sidebar: "drawer", sidebarWidth: 0, pane: "cover" });
  });

  test("tablet portrait: drawer sidebar, the pane slides over the conversation clear of the titlebar's buttons", () => {
    const ipad = shellLayout(834, saved);
    expect(ipad).toMatchObject({ tier: "tablet", sidebar: "drawer", sidebarWidth: 0, pane: "overlay" });
    expect(ipad.paneFit.width).toBe(520);
    expect(ipad.paneRoom).toBe(834 - TITLEBAR_CLUSTER);
    // A pane saved wider than the room keeps the titlebar's buttons in view.
    expect(shellLayout(768, { ...saved, rightPaneWidth: 900 }).paneFit.width).toBe(768 - TITLEBAR_CLUSTER);
  });

  test("the saved sidebar choice doesn't matter below a desktop's width", () => {
    expect(shellLayout(834, { ...saved, sidebarOpen: false })).toEqual(shellLayout(834, saved));
  });

  test("landscape 1024: the sidebar docks, but the pane would squeeze the conversation, so it overlays", () => {
    const l = shellLayout(1024, saved);
    expect(l).toMatchObject({ tier: "desktop", sidebar: "column", sidebarWidth: 256, pane: "overlay" });
    // Over the conversation: from OVERLAY_GAP past the sidebar.
    expect(l.paneRoom).toBe(1024 - 256 - OVERLAY_GAP);
    expect(l.paneFit.width).toBe(520);
  });

  test("closing the sidebar gives a docked pane the room", () => {
    const l = shellLayout(1024, { ...saved, sidebarOpen: false });
    expect(l).toMatchObject({ sidebar: "column", sidebarWidth: 0, pane: "docked" });
    expect(l.paneFit.width).toBe(520);
    expect(1024 - l.paneFit.width).toBeGreaterThanOrEqual(CHAT_MIN);
  });

  test("landscape 1180 and up: everything docks and the conversation keeps CHAT_MIN", () => {
    for (const w of [1080, 1133, 1180, 1194, 1280, 1440]) {
      const l = shellLayout(w, saved);
      expect(l.pane).toBe("docked");
      expect(w - l.sidebarWidth - l.paneFit.width).toBeGreaterThanOrEqual(CHAT_MIN);
    }
  });

  test("a wide sidebar can tip a window into the overlay", () => {
    expect(shellLayout(1180, { ...saved, sidebarWidth: SIDEBAR.max }).pane).toBe("overlay");
  });

  test("no tier ever lays out wider than the window", () => {
    for (let w = 320; w <= 2560; w += 2) {
      for (const sidebarWidth of [SIDEBAR.min, SIDEBAR.default, SIDEBAR.max]) {
        const l = shellLayout(w, { ...saved, sidebarWidth, rightPaneWidth: RIGHT_PANE.max });
        if (l.pane === "docked") expect(l.sidebarWidth + l.paneFit.width + CHAT_MIN).toBeLessThanOrEqual(w);
        if (l.pane === "overlay") expect(l.sidebarWidth + l.paneFit.width).toBeLessThanOrEqual(w);
      }
    }
  });
});

describe("paneAcrossTiers (resizing keeps the pane as it was)", () => {
  test("into the phone tier: an open pane covers the conversation, a closed one stays closed", () => {
    expect(paneAcrossTiers(false, true, "s:1", { rightPaneOpen: true, compactPane: null })).toEqual({ compactPane: "s:1" });
    expect(paneAcrossTiers(false, true, "s:1", { rightPaneOpen: false, compactPane: "s:1" })).toEqual({ compactPane: null });
  });

  test("out of it: the saved layout follows what the phone showed", () => {
    expect(paneAcrossTiers(true, false, "s:1", { rightPaneOpen: false, compactPane: "s:1" })).toEqual({ rightPaneOpen: true });
    expect(paneAcrossTiers(true, false, "s:1", { rightPaneOpen: true, compactPane: null })).toEqual({ rightPaneOpen: false });
    // The phone's pane was for another session: not this one's.
    expect(paneAcrossTiers(true, false, "s:1", { rightPaneOpen: true, compactPane: "s:2" })).toEqual({ rightPaneOpen: false });
  });

  test("within a tier, or with nothing a pane could be about, nothing changes", () => {
    expect(paneAcrossTiers(false, false, "s:1", { rightPaneOpen: true, compactPane: null })).toBeNull();
    expect(paneAcrossTiers(true, false, undefined, { rightPaneOpen: true, compactPane: null })).toBeNull();
  });
});

describe("parseLayout", () => {
  test("malformed values read as defaults; widened keeps surface ids only", () => {
    const v = parseLayout({ sidebarOpen: "yes", rightPaneWidth: 99999, widened: ["terminal", "terminal", 3, "<script>", "Files", "cloudDesktop"] });
    expect(v.sidebarOpen).toBe(true);
    expect(v.rightPaneWidth).toBe(RIGHT_PANE.max);
    expect(v.widened).toEqual(["terminal", "cloudDesktop"]);
    expect(parseLayout(null).widened).toEqual([]);
    expect(parseLayout({ widened: "terminal" }).widened).toEqual([]);
  });
});
